//! Black-box tests: run the real binary, not the library.
//!
//! `CARGO_BIN_EXE_ae` is set by cargo for integration tests of a package with a
//! `[[bin]]` — it is the path to the binary this test run just built, so this
//! exercises argv handling, exit code mapping and stdout for real.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::time::Instant;

use super::parity::Invocation;
use super::parity::capture::ExitOutcome;
use super::parity::capture::raw;
use crate::phase2::run_tmux;
use crate::support::{PANE_WAIT, SETUP_WAIT, first_pane, is_shell, observe, pane_command};
use ae::tool::ToolKind;

#[path = "joptions_spec.rs"]
mod joptions_spec;

/// ae's own doors that a hermetic run must NOT inherit.
///
/// `TMUX`/`TMUX_PANE` make the binary believe it is inside the CALLER'S pane,
/// which is how a launch reaches `switch-client`. The rest are the checkout
/// shape's own doors: inheriting them would let a fixture read the developer's
/// config or pin a version.
const AE_DOORS: [&str; 4] = ["TMUX", "TMUX_PANE", "CONFIG_FILE", "AE_VERSION"];

/// Every process environment fact the hermetic runner removes.
///
/// Adapter-owned config-home variables are derived from the adapters themselves:
/// registering another explicit config home cannot bypass runner isolation.
fn ambient() -> impl Iterator<Item = &'static str> {
    AE_DOORS.into_iter().chain(ae::tool::config_home_envs())
}

/// How long a hermetic scratch may sit in `/tmp` before the next test process
/// sweeps it. Long enough that a concurrent run's directories are never taken.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_hours(1);

/// A scratch path this run names; the runner never creates it, but a child may.
///
/// The product creates it when a fixture's argv reaches a command that writes:
/// a launch stages a default config, and the tools it starts drop `.claude`,
/// `.codex` and a shell history beside it. That those directories now appear
/// under `/tmp` is the isolation WORKING: none of them reaches the developer's
/// own home.
///
/// The owner normally removes it after its child exits, and it is registered
/// with the lane reaper for a process that never gets there. The first
/// allocation still drains the pre-registry `/tmp/ae-hermetic-*` spelling, on
/// age: [`STALE_AFTER`] is far longer than a suite run.
fn run_scratch() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nth = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if nth == 0 {
        sweep_stale_scratches();
    }
    own_root_path(&format!("hermetic.{nth}"))
}

/// Existing, process-private directory for the runner's bare `tmux -L name`
/// lookups. An absent `TMUX_TMPDIR` makes tmux silently fall back to its real
/// socket directory, so this must be created before any child runs.
fn isolated_tmux_tmpdir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let parent = std::env::var_os("TMUX_TMPDIR")
            .filter(|path| !path.is_empty())
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let dir = parent.join(format!("ae-it-tmux-{}", std::process::id()));
        assert!(
            std::fs::create_dir_all(&dir).is_ok(),
            "the runner's tmux directory"
        );
        assert!(
            raw::register_fixture_root(&dir).is_ok(),
            "the runner's tmux directory enters the reaper registry"
        );
        dir
    })
    .as_path()
}

/// The harness binaries the shadow covers, each named by its OWNER
/// (`ToolKind::as_str`) — never by a second list beside the adapter rows.
///
/// The product runs `opencode` by FIXED program name from PATH (the id capture,
/// the board export) and a launch pastes the profile's own command into a pane,
/// so a runner that inherited the developer's PATH would start their real CLI
/// under the hermetic HOME. The `match` is WILDCARD-FREE on purpose: a new
/// `ToolKind` variant stops this compiling until the shadow covers it.
fn shadowed_harnesses() -> Vec<&'static str> {
    [
        ToolKind::Claude,
        ToolKind::Codex,
        ToolKind::Gemini,
        ToolKind::Agy,
        ToolKind::Grok,
        ToolKind::Muse,
        ToolKind::OpenCode,
    ]
    .into_iter()
    .filter_map(|kind| match kind {
        ToolKind::Claude
        | ToolKind::Codex
        | ToolKind::Gemini
        | ToolKind::Agy
        | ToolKind::Grok
        | ToolKind::Muse
        | ToolKind::OpenCode => Some(kind.as_str()),
        // The classifier's failure arm names no harness; a NEW variant must
        // join the array and an arm above before this compiles again.
        ToolKind::Unknown => None,
    })
    .collect()
}

/// A PATH directory whose harness binaries refuse before doing anything.
///
/// A real `opencode` reached through the id capture keeps writing its state
/// under the hermetic HOME for seconds after the test — it raced the lane
/// reaper and made an all-green `just test` exit 1 (#165). Every hermetic
/// child's PATH starts here; a fixture that wants its OWN fake replaces the
/// PATH outright (`run_with_path`, `capture.rs`), so the shadow never hides it.
fn no_real_harness() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let parent = std::env::var_os("TMUX_TMPDIR")
            .filter(|path| !path.is_empty())
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let dir = parent.join(format!("ae-it-shadow-{}", std::process::id()));
        assert!(
            std::fs::create_dir_all(&dir).is_ok(),
            "the harness shadow directory"
        );
        for name in shadowed_harnesses() {
            let fake = dir.join(name);
            assert!(
                std::fs::write(&fake, "#!/bin/sh\nexit 1\n").is_ok(),
                "the shadow {name}"
            );
            assert!(
                std::fs::set_permissions(
                    &fake,
                    std::os::unix::fs::PermissionsExt::from_mode(0o755)
                )
                .is_ok(),
                "an executable shadow {name}"
            );
        }
        assert!(
            raw::register_fixture_root(&dir).is_ok(),
            "the shadow directory enters the reaper registry"
        );
        dir
    })
    .as_path()
}

/// The variable that carries a hermetic child's PATH into its tmux panes.
///
/// A pane starts the default shell as a LOGIN shell, and a login shell reads
/// the system profile before the user's. Debian's `/etc/profile` sets PATH
/// outright for a non-root uid, so a fixture's fakes (and the
/// [`no_real_harness`] shadow) vanish from the pane. A rig that launches seats into
/// panes states that environment instead of inheriting the host's:
/// [`keep_pane_path`] writes the profile that restores this value.
pub(crate) const PANE_PATH: &str = "AE_IT_PANE_PATH";

/// The PATH every hermetic child starts from: the [`no_real_harness`] shadow,
/// then this test process's PATH. A fixture with fakes of its own puts their
/// directory in front of this value, so the shadow still hides every other
/// harness binary.
pub(crate) fn shadowed_path() -> String {
    format!(
        "{}:{}",
        no_real_harness().display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

/// Make `home` a login home whose `.profile` restores [`PANE_PATH`], so a
/// pane's shell runs with the PATH its rig gave the tmux server, whatever the
/// system profile did. A rig that calls this runs its children with HOME set
/// to `home` and `SHELL=/bin/sh` ([`isolated`]): a POSIX login shell reads
/// `/etc/profile`, then `$HOME/.profile`.
pub(crate) fn keep_pane_path(home: &std::path::Path) {
    let profile = format!(
        "# The it fixture's login profile: keep the PATH the rig gave tmux.\n\
         if [ -n \"${{{PANE_PATH}-}}\" ]; then PATH=${PANE_PATH}; export PATH; fi\n"
    );
    assert!(
        std::fs::create_dir_all(home).is_ok(),
        "the pane login home {}",
        home.display()
    );
    assert!(
        std::fs::write(home.join(".profile"), profile).is_ok(),
        "the pane login profile in {}",
        home.display()
    );
}

/// Remove every legacy `/tmp/ae-hermetic-*` scratch older than [`STALE_AFTER`].
fn sweep_stale_scratches() {
    let Ok(entries) = std::fs::read_dir("/tmp") else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("ae-hermetic-")
        {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > STALE_AFTER);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ONE OF THREE DOORS — `clippy.toml` denies `std::process::Command` crate-wide
// and `doors::the_capability_boundary_holds_against_any_lint_relaxation`
// pins the complete inventory of exceptions by asking the compiler for it.
// The door is this ALIAS, so the runner can be built in layers without each
// signature reopening it.
#[allow(
    clippy::disallowed_types,
    reason = "black-box tests must run the product binary; see clippy.toml"
)]
pub(crate) type Command = std::process::Command;

pub(crate) struct Runner {
    command: Command,
    scratch: Option<OwnedScratch>,
    spawned: bool,
}

impl Runner {
    fn new(command: Command, scratch: Option<OwnedScratch>) -> Self {
        Self {
            command,
            scratch,
            spawned: false,
        }
    }

    pub(crate) fn arg<S>(&mut self, arg: S) -> &mut Self
    where
        S: AsRef<std::ffi::OsStr>,
    {
        self.command.arg(arg);
        self
    }

    pub(crate) fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        self.command.args(args);
        self
    }

    pub(crate) fn env<K, V>(&mut self, key: K, value: V) -> &mut Self
    where
        K: AsRef<std::ffi::OsStr>,
        V: AsRef<std::ffi::OsStr>,
    {
        self.command.env(key, value);
        self
    }

    pub(crate) fn env_remove<K>(&mut self, key: K) -> &mut Self
    where
        K: AsRef<std::ffi::OsStr>,
    {
        self.command.env_remove(key);
        self
    }

    pub(crate) fn current_dir<P>(&mut self, dir: P) -> &mut Self
    where
        P: AsRef<std::path::Path>,
    {
        self.command.current_dir(dir);
        self
    }

    pub(crate) fn stdin<S>(&mut self, cfg: S) -> &mut Self
    where
        S: Into<std::process::Stdio>,
    {
        self.command.stdin(cfg);
        self
    }

    pub(crate) fn stdout<S>(&mut self, cfg: S) -> &mut Self
    where
        S: Into<std::process::Stdio>,
    {
        self.command.stdout(cfg);
        self
    }

    pub(crate) fn stderr<S>(&mut self, cfg: S) -> &mut Self
    where
        S: Into<std::process::Stdio>,
    {
        self.command.stderr(cfg);
        self
    }

    pub(crate) fn spawn(&mut self) -> std::io::Result<OwnedChild> {
        if self.spawned {
            return Err(std::io::Error::other("runner already spawned a child"));
        }
        let scratch = self.scratch.take();
        match self.command.spawn() {
            Ok(child) => {
                self.spawned = true;
                Ok(OwnedChild {
                    child: Some(child),
                    scratch,
                })
            }
            Err(error) => {
                // No child exists on an unsuccessful spawn, so keep the
                // owner available for a caller's fallback or retry.
                self.scratch = scratch;
                Err(error)
            }
        }
    }
}

impl std::ops::Deref for Runner {
    type Target = Command;

    fn deref(&self) -> &Self::Target {
        &self.command
    }
}

impl std::ops::DerefMut for Runner {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.command
    }
}

/// A child keeps the command's scratch alive until it exits or is stopped.
pub(crate) struct OwnedChild {
    child: Option<std::process::Child>,
    scratch: Option<OwnedScratch>,
}

impl OwnedChild {
    pub(crate) fn wait_with_output(mut self) -> std::io::Result<std::process::Output> {
        let Some(child) = self.child.take() else {
            return Err(std::io::Error::other("child already reaped"));
        };
        let result = child.wait_with_output();
        drop(self.scratch.take());
        result
    }
}

impl std::ops::Deref for OwnedChild {
    type Target = std::process::Child;

    fn deref(&self) -> &Self::Target {
        let Some(child) = self.child.as_ref() else {
            panic!("owned child already reaped");
        };
        child
    }
}

impl std::ops::DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let Some(child) = self.child.as_mut() else {
            panic!("owned child already reaped");
        };
        child
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut()
            && !matches!(child.try_wait(), Ok(Some(_)))
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(self.child.take());
        drop(self.scratch.take());
    }
}

/// Owns a fixture scratch directory and tears down its tmux children before
/// removing it. The path may start absent: that is the runner's default. Only
/// paths under the system temp directory carrying this process's id are owned.
pub(crate) struct OwnedScratch {
    path: std::path::PathBuf,
    tmux_servers: Vec<std::path::PathBuf>,
}

impl OwnedScratch {
    pub(crate) fn absent(path: std::path::PathBuf) -> Self {
        assert!(
            raw::register_owned_root(&path).is_ok(),
            "a runner scratch enters the reaper registry"
        );
        let tmux_servers = vec![named_tmux_socket(&path, ae::doors::DEFAULT_SERVER_NAME)];
        Self { path, tmux_servers }
    }

    pub(crate) fn existing(path: std::path::PathBuf) -> Self {
        assert!(
            owns_scratch_path(&path),
            "scratch path must be process-owned temp storage"
        );
        let _ = std::fs::remove_dir_all(&path);
        assert!(
            std::fs::create_dir_all(&path).is_ok(),
            "a scratch directory"
        );
        let tmux_servers = vec![named_tmux_socket(&path, ae::doors::DEFAULT_SERVER_NAME)];
        Self { path, tmux_servers }
    }

    /// The suite's scratch root, `<base>/ae<pid>.<start>/<family>.<tag>`
    /// (`scratch::base`): created empty, and registered with the lane's reaper
    /// before any tmux can start there, so a killed test is still reaped.
    pub(crate) fn root(family: &str, tag: &str) -> Self {
        let scratch = Self::existing(own_root_path(&format!("{family}.{tag}")));
        let longest = named_tmux_socket(&scratch.path, "a-sixteen-b-name");
        assert!(
            longest.as_os_str().len() <= super::scratch::SOCKET_PATH_MAX,
            "{} leaves no room for a tmux socket: shorten AE_TEST_TMPDIR or the tag",
            scratch.path.display()
        );
        assert!(
            raw::register_owned_root(&scratch.path).is_ok(),
            "a scratch root enters the reaper registry"
        );
        scratch
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Hand the root to a fixture's own cleanup. It stays registered, so the
    /// lane reaper still removes it if that fixture never runs.
    pub(crate) fn keep(mut self) -> std::path::PathBuf {
        std::mem::take(&mut self.path)
    }

    pub(crate) fn add_tmux_server(&mut self, socket: std::path::PathBuf) {
        self.tmux_servers.push(socket);
    }
}

/// Where tmux places `-L name` beneath this fixture's private `TMUX_TMPDIR`.
pub(crate) fn named_tmux_socket(tmpdir: &std::path::Path, name: &str) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let uid = std::fs::metadata(tmpdir).map_or_else(
            |_| std::fs::metadata(std::env::temp_dir()).map_or(0, |meta| meta.uid()),
            |meta| meta.uid(),
        );
        tmpdir.join(format!("tmux-{uid}")).join(name)
    }
    #[cfg(not(unix))]
    tmpdir.join("tmux-0").join(name)
}

impl std::ops::Deref for OwnedScratch {
    type Target = std::path::Path;

    fn deref(&self) -> &Self::Target {
        self.path()
    }
}

impl AsRef<std::path::Path> for OwnedScratch {
    fn as_ref(&self) -> &std::path::Path {
        self.path()
    }
}

impl AsRef<std::ffi::OsStr> for OwnedScratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path().as_os_str()
    }
}

impl Drop for OwnedScratch {
    fn drop(&mut self) {
        // An absent scratch is deliberately inert: no child can have a live
        // cwd there, and raw::run cannot create capture files inside it.
        if !self.path.exists() || !owns_scratch_path(&self.path) {
            release_process_dir(&self.path);
            return;
        }

        // Every server beneath the root, not only the listed ones: a fixture
        // may start one under any `-L` name with `TMUX_TMPDIR` pointed here.
        // One that survives keeps the root, which the lane reaper retries.
        if !raw::kill_servers_under(&self.path, &self.tmux_servers) {
            return;
        }

        // A pane's command can outlive the server's shutdown briefly. Stop
        // processes carrying this exact scratch path before waiting for them.
        let pattern = self.path.display().to_string();
        let search = pattern
            .strip_prefix('/')
            .map_or_else(|| pattern.clone(), |rest| format!("[/]{rest}"));
        let out = self.path.join(".cleanup-pkill-out");
        let err = self.path.join(".cleanup-pkill-err");
        let _ = raw::run(
            &Invocation::new("pkill").arg("-f").arg(&search),
            &self.path,
            &out,
            &err,
        );

        // A successful kill request does not mean every pane child has exited.
        // Wait for processes whose argv names this owned scratch before unlinking
        // files they may still hold open.
        let out = self.path.join(".cleanup-pgrep-out");
        let err = self.path.join(".cleanup-pgrep-err");
        for _ in 0..40 {
            let status = raw::run(
                &Invocation::new("pgrep").arg("-fl").arg(&search),
                &self.path,
                &out,
                &err,
            );
            let alive =
                status.is_ok_and(|status| !matches!(status.outcome(), ExitOutcome::Code(1)));
            if !alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = super::scratch::remove_fixture_tree(&self.path);
        release_process_dir(&self.path);
    }
}

/// Where [`OwnedScratch::root`] puts a root for this process instance.
fn own_root_path(name: &str) -> std::path::PathBuf {
    super::scratch::own_dir().join(name)
}

/// Remove this process's namespace once its last root is gone.
fn release_process_dir(root: &std::path::Path) {
    if let Some(parent) = root.parent()
        && parent == super::scratch::own_dir()
    {
        let _ = std::fs::remove_dir(parent);
    }
}

fn binary(scratch: Option<OwnedScratch>) -> Runner {
    Runner::new(Command::new(env!("CARGO_BIN_EXE_ae")), scratch)
}

/// How a text of the core under test names itself to an agent: this core is not installed, so by
/// its full path, as one word of a shell.
pub(crate) fn core_word() -> String {
    let path = std::fs::canonicalize(env!("CARGO_BIN_EXE_ae"))
        .unwrap_or_else(|why| panic!("the core under test: {why}"));
    ae::words::shell_word(&path.display().to_string())
}

/// The black-box runner, HERMETIC BY DEFAULT.
///
/// `$HOME` and `$AE_HOME` name a scratch path that does not exist. The runner's
/// `TMUX_TMPDIR` is an existing process-private directory, while the server
/// pair is SET — not dropped — at a socket under a directory that does not
/// exist. Both halves are necessary: an UNSET pair does not mean "no tmux", it
/// means the AMBIENT server, which is the developer's own.
///
/// So a fixture whose argv reaches the LAUNCH grammar cannot build anything:
/// every tmux operation is aimed at a socket that cannot be created, and there
/// is no server to make a session on and no client to switch.
///
/// This is not hypothetical. `sc_022_a_top_level_session_name_is_never_an_unknown_command`
/// passes a bare session name, which IS a launch; with the inherited
/// environment it created a real session on the developer's default tmux server
/// and switched their client to it, twice on 2026-09-04.
///
/// A fixture that wants a real server sets its own pair — by flag, as
/// `_launch` fixtures do, or by `.env(…)`, which wins. See [`ae_hermetic`] for
/// one that also needs the scratch path.
pub(crate) fn ae() -> Runner {
    let scratch = OwnedScratch::absent(run_scratch());
    let dir = scratch.path().to_owned();
    isolated(binary(Some(scratch)), &dir)
}

/// [`ae`], plus an owner for the scratch it was pointed at, for a fixture that
/// asserts nothing was written there. The owner removes it even on panic.
pub(crate) fn ae_hermetic() -> (Runner, OwnedScratch) {
    let dir = run_scratch();
    let scratch = OwnedScratch::absent(dir.clone());
    let command = isolated(binary(None), &dir);
    (command, scratch)
}

fn owns_scratch_path(path: &std::path::Path) -> bool {
    if path.parent() == Some(super::scratch::own_dir()) {
        return true;
    }
    let pid = std::process::id().to_string();
    // The suite deliberately names `/tmp` so its post-gate audit can inspect
    // one stable directory. On macOS, `temp_dir()` is the more specific
    // per-user root, while `/tmp` and its canonical spelling remain the system
    // temp root.
    let in_system_temp = path.starts_with(std::env::temp_dir())
        || path.starts_with("/tmp")
        || path.starts_with("/private/tmp")
        || path.starts_with(super::scratch::base());
    in_system_temp
        && path.components().count() >= 3
        && path.components().any(|component| {
            let component = component.as_os_str().to_string_lossy();
            component.match_indices(&pid).any(|(start, _)| {
                let end = start + pid.len();
                let left_boundary =
                    start == 0 || !component.as_bytes()[start - 1].is_ascii_alphanumeric();
                let right_boundary =
                    end == component.len() || !component.as_bytes()[end].is_ascii_alphanumeric();
                left_boundary && right_boundary
            })
        })
}

/// The server pair a hermetic run is pinned to: a socket in a directory that is
/// never created, so tmux cannot answer and cannot be started.
fn dead_socket(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("no-server").join("tmux.sock")
}

/// Apply the suite's baseline environment to any child process. Individual
/// fixtures may then override only the pane/server facts they are testing.
fn isolated(mut command: Runner, dir: &std::path::Path) -> Runner {
    for name in ambient() {
        command.env_remove(name);
    }
    let path = shadowed_path();
    command
        .env(PANE_PATH, &path)
        .env("PATH", path)
        .env("HOME", dir)
        .env("AE_HOME", dir.join(".ae"))
        .env("TMUX_TMPDIR", isolated_tmux_tmpdir())
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", dead_socket(dir))
        .env("SHELL", "/bin/sh")
        // CHECKOUT-only Go usage URL: a refused loopback so no it-test can
        // reach opencode.ai even if a fixture forgets to override it.
        .env("AE_TEST_GO_USAGE_URL", "http://127.0.0.1:9/")
        .env("AE_TEST_COPILOT_USAGE_URL", "http://127.0.0.1:9/")
        .env("AE_TEST_EVIDENCE_URL", "http://127.0.0.1:9/");
    command
}

/// ONE scratch owner (#159): no test file builds a root of its own, because a
/// root [`OwnedScratch::root`] did not make is one no reaper will ever find.
#[test]
fn no_test_file_rolls_its_own_scratch_root() {
    let banned = [
        concat!("format!(\"", "/tmp/"),
        concat!("temp_dir()", ".join("),
    ];
    let mut scanned = 0;
    let mut found = Vec::new();
    // The shared loader walks `tests/it` recursively (a submodule directory is
    // a test source too) and fails by name on a file it cannot read.
    for (path, text) in crate::support::source_view::tree()
        .iter()
        .filter(|(path, _)| path.starts_with("tests/it/"))
    {
        let squashed: String = text.split_whitespace().collect();
        scanned += 1;
        for pattern in banned {
            if squashed.contains(pattern) {
                found.push(format!("{path}: {pattern}"));
            }
        }
    }
    assert!(
        scanned > 40,
        "the guard scanned {scanned} files; it did not run"
    );
    assert!(found.is_empty(), "use OwnedScratch::root: {found:?}");
}

/// The harness shadow is FIRST in a hermetic child's PATH, and a fixture that
/// brings its own fake still wins: such a fixture REPLACES the PATH, and the
/// shadow lives only in the PATH [`isolated`] builds.
#[test]
fn the_harness_shadow_is_first_and_never_hides_a_fixtures_fake() {
    let scratch = OwnedScratch::absent(run_scratch());
    let dir = scratch.path().to_owned();
    let probe = |command: &str, path: Option<String>| -> String {
        let mut probe = isolated(Runner::new(Command::new("/bin/sh"), None), &dir);
        if let Some(path) = path {
            probe.env("PATH", path);
        }
        let out = probe
            .arg("-c")
            .arg(command)
            .output()
            .expect("the probe runs");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let probed = ToolKind::OpenCode.as_str();
    assert_eq!(
        probe(&format!("command -v {probed}"), None),
        no_real_harness().join(probed).display().to_string(),
        "an untouched PATH resolves the shadow"
    );
    let fake = dir.join("bin");
    assert!(std::fs::create_dir_all(&fake).is_ok(), "the fixture bin");
    let opencode = fake.join(probed);
    assert!(std::fs::write(&opencode, "#!/bin/sh\nexit 1\n").is_ok());
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            std::fs::set_permissions(&opencode, std::fs::Permissions::from_mode(0o755)).is_ok()
        );
    }
    assert_eq!(
        probe(
            &format!("command -v {probed}"),
            Some(format!("{}:/usr/bin:/bin", fake.display()))
        ),
        opencode.display().to_string(),
        "a replaced PATH keeps the fixture's own fake first"
    );
}

/// The child half of the panic pin: a scratch owner holding a tmux server
/// under a name the owner was never told about, then an assertion failure.
#[test]
fn scratch_owner_panic_child() {
    let Some(name) = std::env::var_os("AE_SCRATCH_PANIC_CHILD") else {
        return;
    };
    let report = std::env::var_os("AE_SCRATCH_PANIC_REPORT").expect("the report path");
    let scratch = OwnedScratch::root("r1", "child");
    std::fs::write(report, scratch.path().as_os_str().as_encoded_bytes()).expect("the report");
    let started = raw::run(
        &Invocation::new("tmux")
            .arg("-f")
            .arg("/dev/null")
            .arg("-L")
            .arg(&name)
            .arg("new-session")
            .arg("-d"),
        &scratch,
        &scratch.join("start-out"),
        &scratch.join("start-err"),
    )
    .expect("the child's server starts");
    assert!(matches!(started.outcome(), ExitOutcome::Code(0)));
    // The pin is about what a panic leaves behind, so the server's pane is past
    // tmux's forked child first: that child outlives the server until it can
    // take its signals, under the server's own argv (#267).
    let name = name.to_string_lossy();
    let read = |args: &[&str]| {
        let mut words = vec!["-L".to_owned(), name.clone().into_owned()];
        words.extend(args.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&words, &scratch)
    };
    let deadline = Instant::now() + PANE_WAIT;
    let pane = first_pane(read, &["-a"], deadline);
    pane_command(read, &pane, deadline, is_shell);
    panic!("the injected panic");
}

/// Kills the panic pin's server by its unique name, whatever the owner did.
struct NamedServerCleanup(std::path::PathBuf, String);

impl Drop for NamedServerCleanup {
    fn drop(&mut self) {
        let _ = raw::run(
            &Invocation::new("pkill").arg("-f").arg(&self.1),
            &self.0,
            &self.0.join("pkill-out"),
            &self.0.join("pkill-err"),
        );
    }
}

/// A test that panics while it owns a scratch root leaves neither the root
/// nor ANY tmux server started beneath it — not only the one it listed.
#[test]
fn a_panicking_test_leaves_no_scratch_and_no_tmux_server() {
    let probe = OwnedScratch::root("r1", "parent");
    let name = format!("aeitpanic{}", std::process::id());
    let _cleanup = NamedServerCleanup(probe.path().to_owned(), name.clone());
    let child = std::env::current_exe().expect("the integration test binary");
    let status = raw::run(
        &Invocation::new(child)
            .arg("--exact")
            .arg("cli::scratch_owner_panic_child")
            .env("AE_SCRATCH_PANIC_CHILD", &name)
            .env("AE_SCRATCH_PANIC_REPORT", probe.join("root")),
        &probe,
        &probe.join("child-out"),
        &probe.join("child-err"),
    )
    .expect("the panicking child runs");
    let root = std::fs::read_to_string(probe.join("root")).expect("the child's root");
    let output = std::fs::read_to_string(probe.join("child-out")).unwrap_or_default();
    assert!(
        matches!(status.outcome(), ExitOutcome::Code(101)),
        "the child must fail by its panic: {output}"
    );
    let alive = raw::run(
        &Invocation::new("pgrep").arg("-f").arg(&name),
        &probe,
        &probe.join("pgrep-out"),
        &probe.join("pgrep-err"),
    )
    .is_ok_and(|status| matches!(status.outcome(), ExitOutcome::Code(0)));
    assert!(
        !alive,
        "the panicking test left its tmux server -L {name} running"
    );
    assert!(
        !std::path::Path::new(&root).exists(),
        "the panicking test left its scratch root {root}"
    );
}

#[test]
fn the_black_box_runner_cannot_see_the_developers_own_home_or_tmux() {
    // THE GUARD ON THE RUNNER ITSELF. Every other black-box fixture rests on
    // this, and the failure it prevents is invisible from inside a passing
    // test: a fixture that reaches the real state root still asserts whatever
    // it asserted, and the damage is somewhere else entirely.
    let (command, dir) = ae_hermetic();
    let seen: std::collections::HashMap<String, Option<String>> = command
        .get_envs()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect();

    for door in ambient() {
        assert_eq!(
            seen.get(door),
            Some(&None),
            "{door} is not dropped by the runner"
        );
    }
    for name in ae::tool::config_home_envs() {
        assert_eq!(
            seen.get(name),
            Some(&None),
            "{name} is not dropped from the adapter config-home set"
        );
    }
    for (key, expected) in [
        ("HOME", dir.path().to_owned()),
        ("AE_HOME", dir.join(".ae")),
        ("TMUX_TMPDIR", isolated_tmux_tmpdir().to_owned()),
        ("AE_TMUX_SERVER", dead_socket(&dir)),
    ] {
        assert_eq!(
            seen.get(key).cloned().flatten(),
            Some(expected.display().to_string()),
            "{key} does not name the run's own scratch"
        );
    }
    assert!(
        isolated_tmux_tmpdir().is_dir(),
        "the runner's TMUX_TMPDIR does not exist"
    );
    let probe_args = ["-L", "ae", "ls"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let (probe_success, probe_stdout) = run_tmux(&probe_args, isolated_tmux_tmpdir());
    assert!(!probe_success, "runner tmux listed a server");
    assert!(
        probe_stdout.is_empty(),
        "runner tmux produced a session listing: {probe_stdout}"
    );
    // The point, stated as the comparison it is.
    let mine = std::env::var("HOME").unwrap_or_default();
    assert_ne!(
        seen.get("HOME").cloned().flatten(),
        Some(mine),
        "the runner hands the child the developer's own HOME"
    );
    assert_eq!(
        seen.get("AE_TMUX_SERVER_KIND").cloned().flatten(),
        Some("socket".to_owned()),
        "the server pair is not TYPED, so the value is not read as a socket"
    );
    assert_eq!(
        seen.get("SHELL").cloned().flatten(),
        Some("/bin/sh".to_owned()),
        "the baseline child shell is not fixed"
    );
    // THE HALF THAT WAS MISSING THE FIRST TIME: an unset pair is not "no tmux",
    // it is the AMBIENT server. The pair is set, and its directory is absent.
    assert!(
        !dead_socket(&dir)
            .parent()
            .is_some_and(std::path::Path::exists),
        "the run's socket directory exists, so a server can be started in it"
    );
    // The runner itself does NOT create the scratch: a forgetful fixture meets a
    // missing state root rather than a usable one.
    assert!(!dir.exists(), "the runner created its scratch");
    // Two runners never share one, so one fixture cannot see another's writes.
    assert_ne!(ae_hermetic().1.path(), ae_hermetic().1.path());

    // The cleanup floor is exercised in both directions: a correctly named
    // process-owned path is accepted, while a broad or pid-less path is not.
    assert!(!owns_scratch_path(std::path::Path::new("/tmp")));
    assert!(owns_scratch_path(&own_root_path("hermetic.0")));
    assert!(!owns_scratch_path(std::path::Path::new(
        "/tmp/ae-hermetic-without-a-process-id"
    )));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    // Deliberately outside the owner's grammar: no process id anywhere in it.
    let unowned = std::path::Path::new("/tmp").join(format!("ae-unowned-guard-no-process-{nonce}"));
    assert!(
        std::fs::create_dir_all(&unowned).is_ok(),
        "an unowned scratch"
    );
    let guard = OwnedScratch::absent(unowned.clone());
    drop(guard);
    let remains = unowned.is_dir();
    let _ = std::fs::remove_dir_all(&unowned);
    assert!(remains, "an unowned scratch was removed");
}

/// Run one GENERATED SESSION HELPER — a shim the launch wrote — as a black-box
/// process, or this integration binary's own `current_exe()` for the bounded
/// `--list` test inventory in `gate`.
#[allow(
    clippy::disallowed_types,
    reason = "the black-box tests' door: a generated session helper, or this integration binary's own current_exe for a bounded --list inventory, must be RUN to be proven; see clippy.toml"
)]
pub(crate) fn helper(path: &std::path::Path) -> Runner {
    let scratch = OwnedScratch::absent(run_scratch());
    let dir = scratch.path().to_owned();
    isolated(Runner::new(Command::new(path), Some(scratch)), &dir)
}

/// Run a session helper reached BY NAME, through `PATH`.
#[allow(
    clippy::disallowed_types,
    reason = "the black-box tests' second door: a helper reached by name is a process started AS that name; see clippy.toml"
)]
pub(crate) fn helper_by_name(name: &str) -> Runner {
    let scratch = OwnedScratch::absent(run_scratch());
    let dir = scratch.path().to_owned();
    isolated(Runner::new(Command::new(name), Some(scratch)), &dir)
}

// The FIFO fixture.
#[allow(
    clippy::disallowed_types,
    reason = "the FIFO fixture: safe std cannot make a FIFO, mkfifo(1) can; see clippy.toml"
)]
pub(crate) fn mkfifo(path: &std::path::Path) {
    let status = std::process::Command::new("mkfifo").arg(path).status();
    assert!(
        matches!(status, Ok(status) if status.success()),
        "a FIFO at {}",
        path.display()
    );
}

/// Hold an attached tmux client on `session` for watched-pane tests: a
/// control-mode attach whose current pane and fresh activity are what the
/// attention half of the quiet gate reads. Killed on drop. Piped stdin stays
/// open so the attach never sees EOF; output is discarded, so it never
/// blocks on a full pipe either.
pub(crate) fn tmux_attached_client(
    sock: &std::path::Path,
    session: &str,
) -> std::io::Result<OwnedChild> {
    tmux_client(sock, &["-C", "attach-session", "-t", session], None)
}

/// A private control client with an explicit terminal identity and no influence
/// on the pane output stream or window size.
pub(crate) fn tmux_control_client_with_term(
    sock: &std::path::Path,
    session: &str,
    term: &str,
) -> std::io::Result<OwnedChild> {
    tmux_client(
        sock,
        &[
            "-C",
            "attach-session",
            "-E",
            "-f",
            "no-output,ignore-size",
            "-t",
            session,
        ],
        Some(term),
    )
}

/// `true` once `channel` is signalled (`wait-for -S`) on the server at `sock`,
/// `false` at `limit` or if the server goes: a signal that never comes is a
/// red that ARRIVES, never a stalled lane.
pub(crate) fn tmux_signalled(
    sock: &std::path::Path,
    channel: &str,
    limit: std::time::Duration,
) -> bool {
    tmux_client(sock, &["wait-for", channel], None)
        .ok()
        .and_then(|child| bounded(child, limit))
        .is_some_and(|out| out.status.success())
}

/// A pending `wait-for channel` client on the server at `sock`, started and
/// handed over. The caller ends it: a signal on `channel` releases it, then the
/// caller reaps it. Dropping it alive kills it, and a killed waiter keeps a
/// server descriptor until the channel's next signal.
pub(crate) fn tmux_waiter(sock: &std::path::Path, channel: &str) -> std::io::Result<OwnedChild> {
    tmux_client(sock, &["wait-for", "--", channel], None)
}

/// How many descriptors process `pid` holds open: `/proc/<pid>/fd` on Linux,
/// the numeric `f` fields of `lsof` on macOS (cwd, txt and the other
/// pseudo-descriptors are not numeric). `lsof` runs through the harness's one
/// child door.
pub(crate) fn descriptor_count(pid: u32) -> usize {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap_or_else(|why| panic!("descriptors of {pid}: {why}"))
            .count()
    }
    #[cfg(not(target_os = "linux"))]
    {
        static ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = ROOT.get_or_init(|| OwnedScratch::root("fds", "lsof").keep());
        let call = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = root.join(format!("{call}.out"));
        let err = root.join(format!("{call}.err"));
        let status = raw::run(
            &Invocation::new("/usr/sbin/lsof")
                .arg("-a")
                .arg("-p")
                .arg(pid.to_string())
                .arg("-F")
                .arg("f"),
            root,
            &out,
            &err,
        )
        .unwrap_or_else(|why| panic!("lsof for {pid}: {why}"));
        let listing = std::fs::read_to_string(&out).unwrap_or_default();
        assert!(
            matches!(status.outcome(), ExitOutcome::Code(0)),
            "lsof for {pid}: {}",
            std::fs::read_to_string(&err).unwrap_or_default()
        );
        let _ = std::fs::remove_file(&out);
        let _ = std::fs::remove_file(&err);
        listing
            .lines()
            .filter(|line| {
                line.strip_prefix('f').is_some_and(|fd| {
                    !fd.is_empty() && fd.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
            .count()
    }
}

/// A real tmux client on `sock` running `tail`: the sixth door, shared by the
/// attach above and the bounded signal wait.
#[allow(
    clippy::disallowed_types,
    reason = "the black-box tests' sixth door: an attached client must be a real process to be listed; see clippy.toml"
)]
fn tmux_client(
    sock: &std::path::Path,
    tail: &[&str],
    term: Option<&str>,
) -> std::io::Result<OwnedChild> {
    let mut runner = Runner::new(Command::new("tmux"), None);
    runner
        .arg("-S")
        .arg(sock)
        .args(tail)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .env_remove("TMUX")
        .env_remove("TMUX_PANE");
    if let Some(term) = term {
        runner.env("TERM", term);
    }
    runner.spawn()
}

/// Run `git` with `args` in `repo` for TEST FIXTURE SETUP — a repo the git it-
/// tests build to exercise the preview's git facts.
#[allow(
    clippy::disallowed_types,
    clippy::expect_used,
    reason = "a door: builds real fixture repos for the preview's git-facts tests (cli.rs is inventoried); a fixture that cannot run git must panic loudly, like the #[test] callers it feeds"
)]
pub(crate) fn git_in(repo: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("git should run for fixture setup");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Wait at most `limit` for a spawned `child`: `Some(output)` if it exited,
/// `None` if it had to be killed.
pub(crate) fn bounded(
    mut child: OwnedChild,
    limit: std::time::Duration,
) -> Option<std::process::Output> {
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if started.elapsed() <= limit => {}
            // Timed out, or the wait itself failed: either way the child is
            // still ours and possibly blocked, so it is killed and reaped
            // before the `None` — never dropped alive (review NIT).
            Ok(None) | Err(_) => break,
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// `ae --version` answers in four lines: ae, tmux floor, automatic-upgrade
/// policy, and last-check state. All four are read-only diagnostics.
#[test]
fn version_prints_the_version_line_and_the_tmux_floor_and_exits_zero() {
    let out = ae()
        .arg("--version")
        .output()
        .expect("the ae binary should run");

    assert!(out.status.success(), "exit status: {:?}", out.status);
    let stdout = String::from_utf8(out.stdout).expect("stdout should be utf-8");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some(format!("ae {}", env!("CARGO_PKG_VERSION")).as_str()),
        "{stdout}"
    );
    let floor = lines.get(1).copied().unwrap_or_default();
    assert!(floor.starts_with("tmux "), "{stdout}");
    assert!(
        floor.contains(&ae::tmux_floor::REQUIRED.to_string()),
        "the line names the floor it is measured against: {stdout}"
    );
    assert_eq!(
        lines.get(2).copied(),
        Some("auto-upgrade: unavailable (checkout builds never auto-upgrade)"),
        "{stdout}"
    );
    assert_eq!(
        lines.get(3).copied(),
        Some("upgrade-check: not read for this binary shape"),
        "{stdout}"
    );
    assert_eq!(lines.len(), 4, "{stdout}");
}

#[test]
fn sc_022_an_unknown_option_exits_two_and_diagnoses_on_stderr() {
    // One parser answers `--frobnicate`, whatever path reaches the binary.
    let out = ae()
        .arg("--frobnicate")
        .output()
        .expect("the ae binary should run");

    assert_eq!(out.status.code(), Some(2), "exit status: {:?}", out.status);
    assert!(
        out.stdout.is_empty(),
        "stdout must stay empty for a machine caller, got {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
    assert!(stderr.contains("--frobnicate"), "stderr: {stderr}");
    assert!(
        stderr.contains("--worktree"),
        "and it names what a launch does accept: {stderr}"
    );
}

/// The half of the usage-error rule the DISPATCHER owns, through the public
/// binary.
#[test]
fn an_unknown_list_flag_is_a_usage_error() {
    let out = ae()
        .arg("list")
        .arg("--frobnicate")
        .output()
        .expect("the ae binary should run");

    assert_eq!(out.status.code(), Some(2), "exit status: {:?}", out.status);
    assert!(
        out.stdout.is_empty(),
        "stdout must stay empty: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
    assert!(stderr.contains("--frobnicate"), "stderr: {stderr}");
}

#[test]
fn sc_022_a_top_level_session_name_is_never_an_unknown_command() {
    // THE EXHIBIT for the runner's isolation. This word reaches the LAUNCH
    // grammar, and with an inherited `$HOME` and `$TMUX` this test CREATED a
    // real session in the developer's `~/.ae` on their default tmux server and
    // switched their client to it (measured 2026-09-04). `ae()` is hermetic
    // now, so the launch refuses on a state root that is not there — which is
    // still not a usage error, and still says nothing about an unknown
    // command.
    let (mut command, root) = ae_hermetic();
    let out = command
        .arg("my-feature")
        .output()
        .expect("the ae binary should run");

    assert_ne!(
        out.status.code(),
        Some(2),
        "a session name is not usage-wrong"
    );
    assert!(out.stdout.is_empty(), "stdout: {:?}", out.stdout);
    let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
    assert!(
        !stderr.contains("unknown"),
        "the row forbids this phrase for such a token: {stderr}"
    );
    // THE REGRESSION GUARD, at the two configured destinations the damage showed.
    // No server was started at this run's socket, and no session was built at
    // this run's state path.
    assert!(
        !dead_socket(&root)
            .parent()
            .is_some_and(std::path::Path::exists),
        "a tmux server was started: {stderr}"
    );
    assert!(
        !root
            .join(".ae")
            .join("sessions")
            .join("my-feature")
            .exists(),
        "the fixture built a session: {stderr}"
    );
}

#[test]
fn criterion_1_the_real_list_and_ls_surfaces_answer_over_a_real_state_root() {
    // THE REFUSAL IS GONE.
    let root = scratch("entry-point");
    plant_session(&root, "AlphaR");
    plant_session(&root, "ZetaR");

    for spelling in ["list", "ls"] {
        for json in [false, true] {
            let mut command = ae();
            command.env("AE_HOME", &root).arg(spelling);
            if json {
                command.arg("--json");
            }
            let out = command.output().expect("the ae binary should run");
            let stdout = String::from_utf8(out.stdout).expect("stdout should be utf-8");
            let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");

            // Per-surface (gate blob 8cccbe44 / OC-P3-HUMAN-DIAGNOSTIC vs
            // OC-P3-JSON-WARNING): incomplete-human rc is open; JSON process rc
            // is retained.
            if json {
                assert_eq!(
                    out.status.code(),
                    Some(0),
                    "{spelling}/json={json}: {stderr}"
                );
            }
            assert!(
                !stderr.contains("no session source"),
                "{spelling}/json={json}: the unwired refusal came back: {stderr}"
            );
            assert!(
                stdout.contains("AlphaR") && stdout.contains("ZetaR"),
                "{spelling}/json={json}: the planted sessions did not reach output: {stdout}"
            );
            // THE STATUS IS `unknown`, AND THAT IS THE WHOLE POINT. The
            // transport really ran: these sessions record a server that is not
            // running, so the query FAILED — and an unanswerable query is
            // `unknown`, never `stopped`. If the
            // transport reported a SUCCESSFUL EMPTY query instead of a failure,
            // every one of these rows would say `stopped`: ae would be asserting
            // these sessions are gone on the strength of a question that got
            // no answer.
            assert!(
                stdout.contains("unknown"),
                "{spelling}/json={json}: an unverifiable session must be unknown: {stdout}"
            );
            assert!(
                !stdout.contains("stopped"),
                "{spelling}/json={json}: nothing was proven absent, so nothing may say \
                 stopped: {stdout}"
            );
            if json {
                assert!(
                    stdout.contains(r#""schema_version":2"#),
                    "{spelling}: the successor document is what reached stdout: {stdout}"
                );
                // INCOMPLETE, and correctly so: these sessions record a server,
                // ae is entitled to ask it, and this build cannot.
                assert!(
                    stdout.contains(r#""inventory_complete":false"#),
                    "{spelling}: a build that cannot query must not claim completeness: {stdout}"
                );
            } else {
                assert!(
                    !stderr.is_empty(),
                    "{spelling}: and the human surface says so on stderr"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Run `git` with `args` and return its stdout, or `None` if it could not run.
fn git(args: &[&str]) -> Option<String> {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch = OwnedScratch::root("git", "in");
    let out = scratch.join("out");
    let err = scratch.join("err");
    let mut invocation = Invocation::new("git");
    for arg in args {
        invocation = invocation.arg(arg);
    }
    let status = raw::run(&invocation, manifest, &out, &err).ok()?;
    let text = std::fs::read_to_string(&out).ok();
    let _ = std::fs::remove_dir_all(&scratch);
    matches!(status.outcome(), ExitOutcome::Code(0)).then_some(text?)
}

#[test]
fn criterion_1_the_opposed_control_is_that_the_phase_2_baseline_still_refused() {
    // A POSITIVE WITHOUT AN OPPOSED CONTROL PROVES LESS THAN IT LOOKS. The arm
    // above shows `list` and `ls` answer today; this one shows they did NOT
    // before, so the change is attributable to this work rather than to a
    // refusal that was never reachable in the first place.
    let Some(removal) = git(&[
        "log",
        "-S",
        "NO_SESSION_SOURCE",
        "--format=%H",
        "--",
        "src/lib.rs",
    ]) else {
        panic!("this control needs git and the repository history to be present");
    };
    let removal = removal
        .lines()
        .next()
        .unwrap_or_else(|| panic!("the refusal constant must appear in history"))
        .to_owned();
    let baseline = format!("{removal}^:src/lib.rs");
    let Some(before) = git(&["show", &baseline]) else {
        panic!("the baseline tree must be readable: {baseline}");
    };

    // THE OPPOSED CONTROL: the baseline refused, and had no callable render path
    // from the entry point — `run` handed `run_with` no source at all.
    assert!(
        before.contains("NO_SESSION_SOURCE"),
        "the baseline must still carry the refusal, or it is not the opposed control"
    );
    assert!(
        before.contains("no session source is wired"),
        "including the message a user would have seen"
    );
    assert!(
        before.contains("run_with(args, None, out, err)"),
        "and its entry point reached no world at all"
    );

    // TODAY: neither the constant nor its message exists anywhere in the crate.
    let Ok(now) = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"),
    ) else {
        panic!("src/lib.rs must be readable");
    };
    assert!(
        !now.contains("NO_SESSION_SOURCE") && !now.contains("no session source is wired"),
        "the refusal is gone from the product, not merely unreachable"
    );
}

#[test]
fn a_machine_that_cannot_say_where_its_state_lives_is_told_so() {
    // The one remaining refusal, and it is about THIS INVOCATION rather than
    // about the build: no AE_HOME, no HOME, nothing to enumerate from.
    let out = ae()
        .env_clear()
        .arg("list")
        .output()
        .expect("the ae binary should run");

    assert_eq!(out.status.code(), Some(1), "{:?}", out.status);
    assert!(out.stdout.is_empty(), "stdout must stay empty");
    let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
    assert!(stderr.contains(ae::NO_STATE_ROOT), "stderr: {stderr}");
}

#[test]
fn quota_is_a_real_public_read_only_command() {
    let root = scratch("quota-public");
    std::fs::write(
        root.join("config"),
        "[profiles]\nclaude = claude\ncodex = codex\ngrok = grok\n",
    )
    .expect("quota config");
    let id = "01a08046-1974-7352-ade3-81a786200795";
    std::fs::create_dir_all(root.join("sessions/fleet-one")).expect("fleet session");
    std::fs::write(
        root.join("sessions/fleet-one/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=codex\nharness_session.main={id}\nagent_bin.main=codex\n"
        ),
    )
    .expect("fleet meta");
    std::fs::create_dir_all(root.join(".codex/sessions/2026/09/08")).expect("Codex day directory");
    std::fs::write(
        root.join(format!(
            ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
        )),
        include_bytes!("../fixtures/quota/codex-rollout.jsonl"),
    )
    .expect("Codex rollout");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("sentinel bin");
    let marker = root.join("invoked");
    for name in [
        "tmux", "claude", "codex", "grok", "agy", "opencode", "gemini",
    ] {
        let path = bin.join(name);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf called > '{}'\nexit 99\n",
                marker.display()
            ),
        )
        .expect("sentinel program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("executable sentinel");
        }
    }
    let before = byte_tree(&root);
    let out = ae()
        .env("HOME", &root)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .env("PATH", &bin)
        .current_dir(&root)
        .arg("quota")
        .output()
        .expect("ae quota should run");
    assert!(out.status.success(), "{:?}", out.status);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 table");
    assert!(stdout.starts_with("PROFILES"), "{stdout}");
    assert!(stdout.contains("claude · ~/.claude"), "{stdout}");
    assert!(
        stdout.contains("codex · ~/.codex · unidentified") && stdout.contains("(fleet-one:lead)"),
        "{stdout}"
    );
    assert!(stdout.contains("unknown"), "{stdout}");
    assert!(
        stdout.contains("unsupported") && stdout.contains("/usage in grok"),
        "{stdout}"
    );
    assert!(
        stdout.lines().all(|line| line.chars().count() <= 200),
        "{stdout}"
    );
    assert_eq!(
        byte_tree(&root),
        before,
        "ae quota changed scratch HOME bytes"
    );
    assert!(!marker.exists(), "ae quota executed a sentinel program");
    let _ = std::fs::remove_dir_all(&root);
}

pub(crate) fn byte_tree(root: &std::path::Path) -> Vec<(String, Option<Vec<u8>>)> {
    fn visit(
        root: &std::path::Path,
        dir: &std::path::Path,
        out: &mut Vec<(String, Option<Vec<u8>>)>,
    ) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("snapshot directory: {error}"))
            .map(|entry| entry.unwrap_or_else(|error| panic!("snapshot entry: {error}")))
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap_or_else(|error| panic!("snapshot path below root: {error}"))
                .to_string_lossy()
                .into_owned();
            if entry
                .file_type()
                .unwrap_or_else(|error| panic!("snapshot kind: {error}"))
                .is_dir()
            {
                out.push((relative, None));
                visit(root, &path, out);
            } else {
                out.push((
                    relative,
                    Some(
                        std::fs::read(path)
                            .unwrap_or_else(|error| panic!("snapshot file: {error}")),
                    ),
                ));
            }
        }
    }

    let mut out = Vec::new();
    visit(root, root, &mut out);
    out
}

/// A scratch state root, short-lived and per-test.
fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = super::cli::OwnedScratch::root("cli", tag).keep();
    assert!(
        std::fs::create_dir_all(dir.join("sessions")).is_ok(),
        "a scratch state root"
    );
    dir
}

/// A durable session the product will discover for itself.
fn plant_session(root: &std::path::Path, name: &str) {
    let dir = root.join("sessions").join(name);
    let server = root.join("no-server.sock");
    assert!(
        !server.exists(),
        "this fixture's whole premise is that nothing answers at {}",
        server.display()
    );
    let written = std::fs::create_dir_all(&dir).and_then(|()| {
        std::fs::write(
            dir.join("meta"),
            format!(
                "mode=local\nseat.main=lead\nprofile.main=cl\ntmux_server_kind=socket\ntmux_server={}\n",
                server.display()
            ),
        )
    });
    assert!(written.is_ok(), "a planted session");
}

#[test]
fn an_unknown_list_flag_exits_two_not_one() {
    // The usage error is decided by argv, before the missing source matters —
    // so `2` must not be swallowed by the unwired path's `1`.
    for tail in [["list", "--frobnicate"], ["ls", "my-feature"]] {
        let out = ae().args(tail).output().expect("the ae binary should run");

        assert_eq!(out.status.code(), Some(2), "{tail:?}: {:?}", out.status);
        assert!(out.stdout.is_empty(), "{tail:?}: stdout must stay empty");
        let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
        assert!(stderr.contains(tail[1]), "{tail:?}: {stderr}");
    }
}

// ── the internal helper surfaces (`_requests`, `_events-tail`, `_state`) ─────
//
// What is proved here is the argv, the exit-code mapping, which stream each
// answer lands on, and the fact that the follow surface actually follows. It
// invokes the BINARY rather than the library, which is what makes it a claim
// about the product.

/// A session meta directory with the events container these tests need.
fn plant_events(root: &std::path::Path, session: &str, lines: &[&str]) -> std::path::PathBuf {
    let dir = root.join("sessions").join(session);
    let mut body = String::new();
    for line in lines {
        body.push_str(line);
        body.push('\n');
    }
    let written =
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("events.jsonl"), body));
    assert!(written.is_ok(), "a planted event container");
    dir
}

const PLANTED_ASK: &str = r#"{"ts":"2026-08-20T16:12:55Z","actor":"lead","action":"ask","target":"worker","ref":"ae-1","actor_slot":"main","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"the planted question"}"#;

#[test]
fn requests_all_prints_the_table_on_stdout_and_says_nothing_else() {
    let root = scratch("requests-all");
    let dir = plant_events(&root, "tg1", &[PLANTED_ASK]);

    let out = ae()
        .arg(ae::cli::REQUESTS)
        .arg(&dir)
        .arg("all")
        .output()
        .expect("the ae binary should run");

    assert_eq!(out.status.code(), Some(0), "{:?}", out.status);
    assert!(out.stderr.is_empty(), "stderr: {:?}", out.stderr);
    // The bytes, not a substring: this surface's whole contract is its bytes.
    // The planted ask is more than seven days old on any clock that runs this.
    let mut expected = ae::requests::header();
    expected.extend_from_slice(
        b"pending  ask      ae-1                         >7d  lead                 worker               the planted question\n",
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&expected)
    );
}

#[test]
fn requests_all_reports_a_retired_target_as_retired_not_pending() {
    let root = scratch("requests-retired");
    let ask = PLANTED_ASK
        .replace(r#""actor_session":"s""#, r#""actor_session":"tg1""#)
        .replace(r#""target_session":"s""#, r#""target_session":"tg1""#);
    let retire = r#"{"ts":"2026-08-20T16:13:00Z","actor":"lead","action":"retire","target":"worker","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"worker.0"}"#;
    let dir = plant_events(&root, "tg1", &[&ask, retire]);

    let out = ae()
        .arg(ae::cli::REQUESTS)
        .arg(&dir)
        .arg("all")
        .output()
        .expect("the ae binary should run");

    assert_eq!(out.status.code(), Some(0), "{:?}", out.status);
    assert!(out.stderr.is_empty(), "stderr: {:?}", out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("retired  ask      ae-1"), "{stdout}");
    assert!(!stdout.contains("pending  ask      ae-1"), "{stdout}");
}

#[test]
fn requests_mine_and_inbox_answer_for_the_pane_tmux_pane_names() {
    // A REAL isolated server, created and stamped through the harness's pinned
    // process door (`-S` addressing).
    let scratch_dir = super::cli::OwnedScratch::root("cli", "id").keep();
    let sock = scratch_dir.join("sock");
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(sock.clone()));
    let tmux = |tail: &[&str]| {
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &scratch_dir)
    };
    let (created, _) = tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "idsess"]);
    assert!(created, "creating the session must succeed");
    let (_, pane) = tmux(&["display-message", "-p", "-t", "idsess", "#{pane_id}"]);
    let pane = pane.trim().to_owned();
    assert!(pane.starts_with('%'), "a pane id, got {pane:?}");
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "worker.0"]).0);
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "worker"]).0);

    // The planted row is routed main -> worker.0 in session `idsess`, so the
    // stamped pane is its addressee and not its asker.
    let root = scratch("requests-identity");
    let planted = PLANTED_ASK
        .replace(r#""actor_session":"s""#, r#""actor_session":"idsess""#)
        .replace(r#""target_session":"s""#, r#""target_session":"idsess""#);
    let dir = plant_events(&root, "idsess", &[&planted]);
    std::fs::write(dir.join("meta"), "session=idsess\n").expect("a meta file");

    let run = |mode: &str| {
        let out = ae()
            .env("TMUX", format!("{},0,0", sock.display()))
            .env("TMUX_PANE", &pane)
            .arg(ae::cli::REQUESTS)
            .arg(&dir)
            .arg(mode)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let inbox = run("inbox");
    let mine = run("mine");
    let _ = tmux(&["kill-server"]);
    let _ = std::fs::remove_dir_all(&scratch_dir);

    assert_eq!(inbox.0, Some(0), "{inbox:?}");
    assert!(inbox.2.is_empty(), "{inbox:?}");
    assert!(
        inbox.1.contains("the planted question"),
        "the addressee sees the row: {inbox:?}"
    );
    assert_eq!(mine.0, Some(0), "{mine:?}");
    assert_eq!(
        mine.1,
        String::from_utf8_lossy(&ae::requests::header()),
        "not the asker, so only the header: {mine:?}"
    );
}

#[test]
fn goal_set_and_clear_rewrite_meta_and_announce_and_fail_loudly_without_a_meta() {
    let root = scratch("goal");
    let dir = root.join("sessions").join("g1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    std::fs::write(dir.join("meta"), "mode=local\nsession=g1\n").expect("a meta file");
    let run = |tail: &[&str]| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::GOAL)
            .arg(&dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let set = run(&["ship", "it\u{7}"]);
    assert_eq!(
        set,
        (Some(0), "Goal set: ship it\n".to_owned(), String::new())
    );
    let meta = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(
        meta, "mode=local\nsession=g1\ngoal=ship it\n",
        "appended, one line, control dropped"
    );
    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(
        events.contains(
            "\"actor\":\"human\",\"action\":\"goal\",\"summary\":\"ship it\",\"schema_version\":1}"
        ),
        "{events}"
    );

    let cleared = run(&["--clear"]);
    assert_eq!(
        cleared,
        (Some(0), "Goal cleared.\n".to_owned(), String::new())
    );
    let meta = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(
        meta, "mode=local\nsession=g1\n",
        "the key is gone, the rest untouched"
    );
    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert_eq!(events.lines().count(), 2);
    assert!(
        events
            .lines()
            .nth(1)
            .unwrap()
            .contains("\"summary\":\"goal cleared\",\"schema_version\":1}"),
        "{events}"
    );
    assert!(
        std::fs::metadata(dir.join("meta.lock")).is_ok(),
        "the lock bash takes"
    );

    // Usage: 2, and nothing touched.
    for tail in [
        vec!["--clear", "extra"],
        vec!["\u{1b}"],
        vec!["--help"],
        vec!["-h", "ignored"],
    ] {
        let usage = run(&tail);
        assert_eq!(usage.0, Some(2), "{tail:?}: {usage:?}");
        assert!(usage.1.is_empty(), "{tail:?}: {usage:?}");
        assert!(usage.2.starts_with("Usage: goal"), "{tail:?}: {usage:?}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("events.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2
    );

    // FAILURE CONTROL: no meta file.
    let bare = root.join("sessions").join("g2");
    std::fs::create_dir_all(&bare).expect("a session dir");
    let out = ae()
        .env_remove("TMUX_PANE")
        .arg(ae::cli::GOAL)
        .arg(&bare)
        .arg("no meta here")
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "no success line: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("goal not recorded: could not write session meta"),
        "{out:?}"
    );
    assert!(
        !bare.join("events.jsonl").exists(),
        "no event for a goal that was not written"
    );
    assert!(!bare.join("meta").exists(), "and no meta was conjured");
}

#[test]
fn goal_reads_the_first_record_or_no_goal_and_reports_an_unreadable_meta() {
    let root = scratch("goal-read");
    let run = |dir: &std::path::Path, tail: &[&str]| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::GOAL)
            .arg(dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let none = (Some(0), "(no goal set)\n".to_owned(), String::new());
    let dir = root.join("sessions").join("r1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    std::fs::write(dir.join("meta"), "mode=local\nsession=r1\n").expect("a meta file");
    assert_eq!(run(&dir, &[]), none, "no record is no goal");
    std::fs::write(
        dir.join("meta"),
        "mode=local\ngoal=first=kept\r\ngoal=second\nsession=r1\n",
    )
    .expect("a meta file");
    assert_eq!(
        run(&dir, &[]),
        (Some(0), "first=kept\r\n".to_owned(), String::new()),
        "head -1, cut -d= -f2-, bytes verbatim"
    );
    assert_eq!(run(&dir, &["ship", "it"]).0, Some(0));
    assert_eq!(
        run(&dir, &[]),
        (Some(0), "ship it\n".to_owned(), String::new()),
        "the record the binary writes reads back"
    );
    assert_eq!(run(&dir, &["--clear"]).0, Some(0));
    assert_eq!(run(&dir, &[]), none, "and so does the clear");

    // No meta at all is no goal.
    let bare = root.join("sessions").join("r2");
    std::fs::create_dir_all(&bare).expect("a session dir");
    assert_eq!(run(&bare, &[]), none);

    // But a meta that exists and cannot be read is REPORTED, never rendered as
    // `(no goal set)` over the failure.
    let unreadable = root.join("sessions").join("r3");
    std::fs::create_dir_all(unreadable.join("meta")).expect("a directory where the meta goes");
    let failed = run(&unreadable, &[]);
    assert_eq!(failed.0, Some(1), "{failed:?}");
    assert!(failed.1.is_empty(), "{failed:?}");
    assert!(
        failed
            .2
            .contains("goal not read: could not read session meta"),
        "{failed:?}"
    );
}

#[test]
fn memo_add_appends_the_tsv_record_and_announces_and_fails_loudly_when_it_cannot() {
    let root = scratch("memo");
    let dir = root.join("sessions").join("m1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    let run = |dir: &std::path::Path, tail: &[&str]| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::MEMO)
            .arg(dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let added = run(&dir, &["add", "--topic", "p2", "one\tline"]);
    let saved = (Some(0), "saved under p2\n".to_owned(), String::new());
    assert_eq!(added, saved, "it confirms the topic");
    let tsv = std::fs::read_to_string(dir.join("memo.tsv")).unwrap();
    let fields: Vec<&str> = tsv.trim_end_matches('\n').split('\t').collect();
    assert_eq!(fields.len(), 4, "{tsv:?}");
    assert!(
        fields[0].ends_with('Z') && fields[0].len() == 20,
        "ts {:?}",
        fields[0]
    );
    assert_eq!(&fields[1..], ["human", "p2", "one line"]);
    assert!(
        std::fs::metadata(dir.join("memo.tsv.lock")).is_ok(),
        "the lock bash takes"
    );
    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(
        events.contains(
            "\"actor\":\"human\",\"action\":\"memo\",\"ref\":\"p2\",\"summary\":\"one line\",\"schema_version\":1}"
        ),
        "{events}"
    );

    // Usage: 2, nothing touched.
    for tail in [
        vec!["add"],
        vec!["add", "--topic", "t"],
        vec!["read", "--topic"],
        vec!["read", "x"],
        vec!["tail", "x"],
        vec!["tail", "1", "2"],
        vec!["show"],
    ] {
        let usage = run(&dir, &tail);
        assert_eq!(usage.0, Some(2), "{tail:?}: {usage:?}");
        assert!(
            usage.2.starts_with("Usage: memo add"),
            "{tail:?}: {usage:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("memo.tsv"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    // FAILURE CONTROL: memo.tsv is a directory, so the append cannot open it.
    // 1, said on stderr, and NO event — the record did not land, so nothing
    // is announced.
    let blocked = root.join("sessions").join("m2");
    std::fs::create_dir_all(blocked.join("memo.tsv")).expect("a directory where the file goes");
    let failed = run(&blocked, &["add", "cannot land"]);
    assert_eq!(failed.0, Some(1), "{failed:?}");
    assert!(failed.1.is_empty());
    assert!(
        failed
            .2
            .contains("memo not recorded: could not append to memo.tsv"),
        "{failed:?}"
    );
    assert!(
        !blocked.join("events.jsonl").exists(),
        "no event for a memo that was not recorded"
    );
}

#[test]
fn memo_read_and_tail_render_the_frozen_shape_and_report_an_unreadable_file() {
    let root = scratch("memo-read");
    let run = |dir: &std::path::Path, tail: &[&str]| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::MEMO)
            .arg(dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let empty = (Some(0), String::new(), String::new());
    // No memo file at all is empty output at 0.
    let dir = root.join("sessions").join("r1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    assert_eq!(run(&dir, &["read"]), empty);
    assert_eq!(run(&dir, &["tail", "3"]), empty);

    // One record the binary wrote, one written externally: the renderer's exact
    // shape over both; the bare call is `read`; `tail 1` is the last record.
    let added = run(&dir, &["add", "--topic", "p2", "one\tline"]).0;
    assert_eq!(added, Some(0));
    let tsv = std::fs::read_to_string(dir.join("memo.tsv")).unwrap();
    let ts = tsv.split('\t').next().unwrap().to_owned();
    std::fs::write(
        dir.join("memo.tsv"),
        format!("{tsv}2026-01-01T00:00:00Z\tlead\tgeneral\tbash writer\n"),
    )
    .expect("a second record");
    let first = format!("{ts} — human [p2]\none line\n\n");
    let second = "2026-01-01T00:00:00Z — lead\nbash writer\n\n";
    let both = format!("{first}{second}");
    for (tail, expected) in [
        (vec![], both.as_str()),
        (vec!["read"], both.as_str()),
        (vec!["read", "--all"], both.as_str()),
        (vec!["read", "--topic", "p2"], first.as_str()),
        (vec!["read", "--all", "--topic", "p2"], first.as_str()),
        (vec!["tail"], both.as_str()),
        (vec!["tail", "1"], second),
        (vec!["tail", "0"], ""),
    ] {
        assert_eq!(
            run(&dir, &tail),
            (Some(0), expected.to_owned(), String::new()),
            "{tail:?}"
        );
    }

    // A topic filter that matches nothing is empty, and stderr says why.
    let other = run(&dir, &["read", "--topic", "other"]);
    let note = "no memo under 'other'; 'memo list' shows the topics\n";
    assert_eq!(other, (Some(0), String::new(), note.to_owned()));

    // A third record on a topic supersedes the first: the bare read shows the
    // newest record per topic and hints at the full read, which stays one
    // explicit word away and still prints every record.
    let third = "2026-01-01T00:00:09Z — lead [p2]\nnewer p2\n\n";
    std::fs::write(
        dir.join("memo.tsv"),
        format!(
            "{}2026-01-01T00:00:09Z\tlead\tp2\tnewer p2\n",
            std::fs::read_to_string(dir.join("memo.tsv")).unwrap()
        ),
    )
    .expect("a third record");
    let bare = run(&dir, &["read"]);
    assert_eq!(bare.0, Some(0), "{bare:?}");
    assert_eq!(
        bare.1,
        format!(
            "{second}{third}(memo read shows the newest record of 2 of 2 topics, 3 records in all. \
             Every record: memo read --all. One topic's newest 5: memo read --topic <topic>; \
             its history: memo read --all --topic <topic>.)\n"
        ),
        "the superseded record is hidden and the hint names the full read"
    );
    assert_eq!(bare.2, "", "the hint is on stdout, stderr stays empty");
    assert_eq!(
        run(&dir, &["read", "--all"]),
        (Some(0), format!("{first}{second}{third}"), String::new()),
        "--all prints every record, no hint"
    );

    // A directory in the file's place is REJECTED: empty at 0, and never opened.
    let blocked = root.join("sessions").join("r2");
    std::fs::create_dir_all(blocked.join("memo.tsv")).expect("a directory where the file goes");
    assert_eq!(run(&blocked, &["read"]), empty);
    assert_eq!(run(&blocked, &["tail", "1"]), empty);

    // The ONE loud answer, which is what separates it from the quiet three: a
    // REGULAR memo file that exists and cannot be read. Skipped where the
    // platform does not enforce the mode (root reads it anyway), because a test
    // that passes by not testing is worse than one that is not there.
    let unreadable = root.join("sessions").join("r3");
    std::fs::create_dir_all(&unreadable).expect("a session dir");
    let path = unreadable.join("memo.tsv");
    std::fs::write(&path, "2026-01-01T00:00:00Z\tlead\tgeneral\tsecret\n").expect("a record");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o000))
        .expect("mode 000");
    if std::fs::read(&path).is_err() {
        for tail in [vec!["read"], vec!["tail", "1"]] {
            let (code, stdout, stderr) = run(&unreadable, &tail);
            assert_eq!(code, Some(1), "{tail:?}");
            assert_eq!(stdout, "", "nothing is printed for a read that failed");
            assert!(
                stderr.starts_with("ae: memo not read: could not read memo.tsv: "),
                "{tail:?}: {stderr}"
            );
        }
    }
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .expect("mode 644");
}

/// `list` is `read` and `show <topic>` is `read --topic <topic>`: the read's own
/// answer with its bounds, hint and operand rules, and nothing written. Every
/// other shape of the two words stays the usage.
#[test]
fn memo_list_and_show_answer_as_the_reads_they_name_and_refuse_every_other_shape() {
    use ae::memo::{OVERVIEW_TEXT_CHARS, OVERVIEW_TOPICS, TOPIC_RECORDS};
    let root = scratch("memo-alias");
    let run = |dir: &std::path::Path, tail: &[&str]| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::MEMO)
            .arg(dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // One session with no memo at all, and one past every bound of the two
    // reads: two topics, two `p2` records and one character too many.
    let empty = root.join("sessions").join("a1");
    let full = root.join("sessions").join("a2");
    for dir in [&empty, &full] {
        std::fs::create_dir_all(dir).expect("a session dir");
    }
    let filed = |topic: &str, text: &str| format!("2026-01-01T00:00:00Z\tlead\t{topic}\t{text}\n");
    let long = "y".repeat(OVERVIEW_TEXT_CHARS + 1);
    let mut records: Vec<String> = (0..OVERVIEW_TOPICS - 2)
        .map(|n| filed(&format!("filler{n}"), "filler"))
        .collect();
    records.extend((0..=TOPIC_RECORDS).map(|n| filed("p2", &format!("note {n}"))));
    records.push(filed("p2", &long));
    records.extend(["two words", "--all", "--topic"].map(|topic| filed(topic, "one record")));
    std::fs::write(full.join("memo.tsv"), records.concat()).expect("a memo file");
    let before = byte_tree(&root);

    // CONTROL: the three reads give three different answers here, so an alias
    // of the wrong one cannot pass: (records shown, a hint, the long text whole).
    let shape = |tail: &[&str]| {
        let (_, stdout, _) = run(&full, tail);
        (
            stdout.matches(" — lead").count(),
            stdout.contains("(memo read"),
            stdout.contains(&long),
        )
    };
    assert_eq!(shape(&["read"]), (OVERVIEW_TOPICS, true, false));
    assert_eq!(
        shape(&["read", "--topic", "p2"]),
        (TOPIC_RECORDS, true, true)
    );
    assert_eq!(
        shape(&["read", "--topic", ""]),
        (records.len(), false, true)
    );

    // CONTROL, before and after: any other shape is the refusal `read x` gets.
    let usage = run(&full, &["read", "x"]);
    assert_eq!((usage.0, usage.1.as_str()), (Some(2), ""), "{usage:?}");
    for tail in [
        vec!["p2"],
        vec!["list", "p2"],
        vec!["list", ""],
        vec!["list", "--all"],
        vec!["list", "--topic", "p2"],
        vec!["show"],
        vec!["show", "two", "words"],
        vec!["show", "p2", ""],
        vec!["show", "--topic", "p2"],
        vec!["show", "--all", "p2"],
        vec!["show", "p2", "--all"],
    ] {
        assert_eq!(run(&full, &tail), usage, "{tail:?}");
    }

    // Every row is judged, so one run names each alias that is not its read.
    // The topic is ONE operand whatever it looks like: spaces, nothing, a flag.
    let mut wrong = Vec::new();
    let mut judge = |dir: &std::path::Path, alias: &[&str], read: &[&str]| {
        let expected = run(dir, read);
        // Only the read of one topic without a record says something on stderr.
        let noted = matches!(read, ["read", "--topic", _]) && expected.1.is_empty();
        let quiet = expected.2.is_empty();
        assert_eq!((expected.0, quiet), (Some(0), !noted), "{read:?}");
        let answer = run(dir, alias);
        if answer != expected {
            wrong.push(format!("{alias:?}: exit {:?}, {:?}", answer.0, answer.2));
        }
    };
    judge(&empty, &["list"], &["read"]);
    judge(&full, &["list"], &["read"]);
    judge(&full, &["list"], &[]);
    for topic in [
        "p2",
        "two words",
        "two\twords",
        "",
        "--all",
        "--topic",
        "nosuch",
    ] {
        judge(&full, &["show", topic], &["read", "--topic", topic]);
    }
    assert_eq!(byte_tree(&root), before, "a read or a refusal wrote");
    assert!(wrong.is_empty(), "not the read's answer: {wrong:#?}");
}

#[test]
fn a_fifo_in_a_containers_place_is_the_frozen_empty_answer_and_not_a_hang() {
    // Every container read is gated on the path being a regular file: a FIFO —
    // no writer, ever — would otherwise block with no stdout, no stderr and no
    // exit.
    let root = scratch("fifo");
    let dir = root.join("sessions").join("f1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    std::fs::write(dir.join("meta"), "session=f1\n").expect("a meta file");
    mkfifo(&dir.join("events.jsonl"));
    mkfifo(&dir.join("memo.tsv"));
    let limit = std::time::Duration::from_secs(10);
    let run = |sub: &str, tail: &[&str]| {
        let child = ae()
            .env_remove("TMUX_PANE")
            .arg(sub)
            .arg(&dir)
            .args(tail)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should spawn");
        bounded(child, limit).map(|out| {
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        })
    };
    assert_eq!(
        run(ae::cli::STATE, &[]),
        Some((
            Some(0),
            "human state: (none declared)\n".to_owned(),
            String::new()
        )),
        "state read: a FIFO is not a regular file, so there is no declaration"
    );
    let empty = Some((Some(0), String::new(), String::new()));
    assert_eq!(run(ae::cli::MEMO, &["read"]), empty, "memo read");
    assert_eq!(run(ae::cli::MEMO, &["tail", "1"]), empty, "memo tail");
    let requests = run(ae::cli::REQUESTS, &["all"]).expect("requests all exited");
    assert_eq!(requests.0, Some(0), "requests all: {requests:?}");
    assert!(requests.2.is_empty(), "requests all: {requests:?}");
}

/// A FIFO at the LOCK path refuses promptly. A write-open on a FIFO blocks
/// until a reader appears, so without the pre-open gate a `Duration::ZERO`
/// acquire would hang inside `open(2)` before `try_lock` was ever reached —
/// `wait` would bound nothing. The attempt runs on its own thread so a
/// defeated gate makes this test RED, not hung.
#[test]
fn a_fifo_lock_path_refuses_before_the_open_and_never_blocks() {
    let root = scratch("lockfifo");
    let path = root.join("events.jsonl.lock");
    mkfifo(&path);
    let (tx, rx) = std::sync::mpsc::channel();
    let attempt = path.clone();
    std::thread::spawn(move || {
        let _ = tx.send(ae::store::lock(&attempt, std::time::Duration::ZERO));
    });
    let outcome = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("a FIFO lock path must refuse, not block");
    let refused = outcome.expect_err("a FIFO lock path must refuse");
    assert_eq!(
        refused.to_string(),
        format!(
            "{}: the lock path is a fifo — refused before any open",
            path.display()
        ),
        "the refusal names the leg and the path, and comes from the gate"
    );
    assert!(
        std::fs::symlink_metadata(&path).is_ok(),
        "the FIFO itself is left in place"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn state_refuses_without_a_pane_identity_and_writes_nothing() {
    let root = scratch("state-noid");
    let dir = root.join("sessions").join("s1");
    std::fs::create_dir_all(&dir).expect("a session dir");
    let out = ae()
        .env_remove("TMUX_PANE")
        .arg(ae::cli::STATE)
        .arg(&dir)
        .arg("working")
        .arg("nothing should land")
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(1), "{:?}", out.status);
    assert!(out.stdout.is_empty(), "no success line: {:?}", out.stdout);
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("{}\n", ae::state::NO_IDENTITY)
    );
    assert!(
        !dir.join("events.jsonl").exists(),
        "a refused declaration opens nothing"
    );
    // Usage errors are 2, decided before any identity question.
    for tail in [vec!["Working"], vec!["blocked"], vec!["waiting-agent"]] {
        let mut command = ae();
        command
            .env_remove("TMUX_PANE")
            .arg(ae::cli::STATE)
            .arg(&dir);
        command.args(&tail);
        let out = command.output().expect("the ae binary should run");
        assert_eq!(out.status.code(), Some(2), "{tail:?}: {:?}", out.status);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(
                "Usage: state <working|waiting-user|waiting-agent|blocked|done> [reason]"
            ),
            "{tail:?}"
        );
    }

    // The READ needs no identity: it asks about `human` from any shell — and a
    // reason-less declaration keeps its timestamp rather than sliding it into
    // the reason.
    let read = |dir: &std::path::Path| {
        let out = ae()
            .env_remove("TMUX_PANE")
            .arg(ae::cli::STATE)
            .arg(dir)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    assert_eq!(
        read(&dir),
        (
            Some(0),
            "human state: (none declared)\n".to_owned(),
            String::new()
        ),
        "no container yet is no declaration"
    );
    let planted = plant_events(
        &root,
        "s2",
        &[
            r#"{"ts":"2026-08-27T08:00:00Z","actor":"human","action":"state","ref":"working"}"#,
            r#"{"ts":"2026-08-27T08:00:01Z","actor":"lead","action":"state","ref":"done","summary":"not the human's"}"#,
        ],
    );
    assert_eq!(
        read(&planted),
        (
            Some(0),
            "human state: working  (since 2026-08-27T08:00:00Z)\n".to_owned(),
            String::new()
        )
    );
}

#[test]
fn state_declares_for_the_pane_and_a_held_lock_fails_it_at_the_bound() {
    // A real isolated server, as in the requests identity test.
    let scratch_dir = super::cli::OwnedScratch::root("cli", "st").keep();
    let sock = scratch_dir.join("sock");
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(sock.clone()));
    let tmux = |tail: &[&str]| {
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &scratch_dir)
    };
    assert!(tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "stsess"]).0);
    let (_, pane) = tmux(&["display-message", "-p", "-t", "stsess", "#{pane_id}"]);
    let pane = pane.trim().to_owned();
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"]).0);
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "lead"]).0);

    let root = scratch("state-pane");
    let dir = root.join("sessions").join("stsess");
    std::fs::create_dir_all(&dir).expect("a session dir");
    std::fs::write(dir.join("meta"), "session=stsess\n").expect("a meta file");
    let run = |tail: &[&str]| {
        let out = ae()
            .env("TMUX", format!("{},0,0", sock.display()))
            .env("TMUX_PANE", &pane)
            .arg(ae::cli::STATE)
            .arg(&dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let done = run(&["done", "all", "green"]);
    let container = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();

    // Now hold the lock the way a concurrent writer does and try again.
    let lock = std::fs::OpenOptions::new()
        .append(true)
        .open(dir.join("events.jsonl.lock"))
        .expect("the lock file the declaration created");
    lock.lock().expect("an exclusive flock");
    let started = std::time::Instant::now();
    let held = run(&["working", "must not land"]);
    let waited = started.elapsed();
    drop(lock);
    let after_hold = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
    let released = run(&["working", "lands now"]);
    let shown = run(&[]);
    let _ = tmux(&["kill-server"]);
    let _ = std::fs::remove_dir_all(&scratch_dir);

    assert_eq!(done.0, Some(0), "{done:?}");
    assert_eq!(done.1, "Marked lead done: all green\n");
    assert!(done.2.is_empty(), "{done:?}");
    let lines: Vec<&str> = container.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "state line plus the legacy done line: {container}"
    );
    assert!(
        lines[0].contains(
            "\"actor\":\"lead\",\"action\":\"state\",\"ref\":\"done\",\"summary\":\"all green\",\"schema_version\":1}"
        ),
        "{container}"
    );
    assert!(
        lines[1].contains(
            "\"actor\":\"lead\",\"action\":\"done\",\"summary\":\"all green\",\"schema_version\":1}"
        ),
        "{container}"
    );

    assert_eq!(held.0, Some(1), "held lock: {held:?}");
    assert!(
        held.1.is_empty(),
        "no success line under a held lock: {held:?}"
    );
    assert!(held.2.contains("could not lock"), "{held:?}");
    assert!(
        waited >= std::time::Duration::from_secs(5),
        "the 5s bound was honoured: {waited:?}"
    );
    assert!(
        waited < std::time::Duration::from_secs(20),
        "and it is a bound: {waited:?}"
    );
    assert_eq!(
        after_hold, container,
        "nothing was appended under the held lock"
    );

    assert_eq!(released.0, Some(0), "after release: {released:?}");
    let final_lines = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
    assert_eq!(final_lines.lines().count(), 3, "{final_lines}");

    // The READ, from the same pane: the newest of ITS declarations, in the
    // frozen printf, with the timestamp the write recorded (`{"ts":"` is the
    // emitter's first member, so the stamp is bytes 7..27 of the last line).
    let ts = &final_lines.lines().last().expect("a last line")[7..27];
    let line = format!("lead state: working — lands now  (since {ts})\n");
    assert_eq!(shown, (Some(0), line, String::new()));
}

#[test]
fn a_spawned_pane_cannot_declare_waiting_user_but_can_declare_waiting_agent() {
    // A real isolated server, as in the main-slot state test beside this one.
    let scratch_dir = super::cli::OwnedScratch::root("cli", "sp").keep();
    let sock = scratch_dir.join("sock");
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(sock.clone()));
    let tmux = |tail: &[&str]| {
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &scratch_dir)
    };
    assert!(tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "spsess"]).0);
    let (_, pane) = tmux(&["display-message", "-p", "-t", "spsess", "#{pane_id}"]);
    let pane = pane.trim().to_owned();
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "spawned.0"]).0);
    assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "worker"]).0);

    let root = scratch("state-spawned");
    let dir = root.join("sessions").join("spsess");
    std::fs::create_dir_all(&dir).expect("a session dir");
    std::fs::write(dir.join("meta"), "session=spsess\n").expect("a meta file");
    let run = |tail: &[&str]| {
        let out = ae()
            .env("TMUX", format!("{},0,0", sock.display()))
            .env("TMUX_PANE", &pane)
            .arg(ae::cli::STATE)
            .arg(&dir)
            .args(tail)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let refused = run(&["waiting-user", &"x".repeat(120)]);
    let held_after_refusal = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
    let agent_reason = format!(
        "lead: need the ruling on the slice boundaries; details: .local/waiting.md{}",
        "x".repeat(40)
    );
    let accepted = run(&["waiting-agent", &agent_reason]);
    let after_accept = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
    let _ = tmux(&["kill-server"]);
    let _ = std::fs::remove_dir_all(&scratch_dir);

    assert_eq!(refused.0, Some(2), "usage error: {refused:?}");
    assert!(refused.1.is_empty(), "no success line: {refused:?}");
    assert_eq!(
        refused.2,
        format!("{}\n{}", ae::state::SPAWNED_WAITING_USER, ae::state::USAGE),
        "the exact refusal, then the usage block"
    );
    assert!(
        held_after_refusal.is_empty(),
        "a refused declaration writes nothing: {held_after_refusal}"
    );

    assert_eq!(accepted.0, Some(0), "{accepted:?}");
    assert!(
        accepted.1.starts_with("Marked worker waiting-agent: "),
        "{accepted:?}"
    );
    assert!(
        after_accept.contains("\"ref\":\"waiting-agent\""),
        "{after_accept}"
    );
    assert!(
        !after_accept.contains("\"ref\":\"waiting-user\""),
        "{after_accept}"
    );
}

#[test]
fn state_blocked_rejects_a_roster_wait_and_the_suggested_state_records_it() {
    let mut scratch = OwnedScratch::root("cli", "bw");
    let socket = scratch.join("sock");
    scratch.add_tmux_server(socket.clone());
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(socket.clone()));
    let tmux = |tail: &[&str]| {
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &scratch)
    };
    assert!(tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "slice"]).0);
    let (_, pane) = tmux(&["display-message", "-p", "-t", "slice", "#{pane_id}"]);
    let pane = pane.trim();
    assert!(tmux(&["set-option", "-p", "-t", pane, "@ae_slot", "spawned.0"]).0);
    assert!(tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "reviewer"]).0);

    let dir = scratch.join("sessions/slice");
    std::fs::create_dir_all(&dir).expect("session directory");
    std::fs::write(
        dir.join("meta"),
        concat!(
            "schema=2\nmode=local\nsession=slice\n",
            "seat.main=driver\nprofile.main=demo\nagent_bin.main=codex\n",
            "seat.worker.0=driver-api\nprofile.worker.0=demo\nagent_bin.worker.0=codex\n",
            "seat.spawned.0=reviewer\nprofile.spawned.0=demo\nagent_bin.spawned.0=codex\n",
        ),
    )
    .expect("session roster");
    let run = |tail: &[&str]| {
        ae().env("TMUX", format!("{},0,0", socket.display()))
            .env("TMUX_PANE", pane)
            .arg(ae::cli::STATE)
            .arg(&dir)
            .args(tail)
            .output()
            .expect("the ae binary runs")
    };
    let journal = dir.join("events.jsonl");
    let reason = "Waiting for (driver-api) to finish the driver's candidate. The reviewer can continue after the handoff in .local/review.md.";
    let refused = run(&["blocked", reason]);
    let recorded_on_refusal = std::fs::read(&journal);
    let accepted = run(&["waiting-agent", "--on", "driver-api", reason]);
    let content = std::fs::read_to_string(&journal).expect("the typed wait records a state");

    assert!(accepted.status.success(), "{accepted:?}");
    assert!(accepted.stderr.is_empty(), "{accepted:?}");
    assert!(content.contains("\"ref\":\"waiting-agent\""), "{content}");
    assert!(content.contains("\"wait_on\":\"driver-api\""), "{content}");
    assert!(
        !refused.status.success(),
        "blocked wrote {recorded_on_refusal:?}: {refused:?}"
    );
    assert!(refused.stdout.is_empty(), "{refused:?}");
    let error = String::from_utf8(refused.stderr).expect("UTF-8 stderr");
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.contains(r"waiting-agent --on driver-api 'Waiting for (driver-api) to finish the driver'\''s candidate. The reviewer can continue after the handoff in .local/review.md.'"),
        "{error}"
    );
    assert_eq!(
        recorded_on_refusal
            .expect_err("the refusal opens no journal")
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(content.lines().count(), 1, "{content}");

    let external = "The artifact service driver-api-prod returns HTTP 503. The owner and orchestrator can see the retry evidence in .local/review.md.";
    let allowed = run(&["blocked", external]);
    assert!(allowed.status.success(), "{allowed:?}");
    assert!(allowed.stderr.is_empty(), "{allowed:?}");
    let content = std::fs::read_to_string(&journal).expect("the external blocker records a state");
    assert_eq!(content.lines().count(), 2, "{content}");
    assert!(content.contains("\"ref\":\"blocked\""), "{content}");
}

#[test]
fn requests_defaults_to_mine_and_refuses_at_one_with_no_identity() {
    // The default mode is `mine`, and outside a pane `mine` cannot be answered.
    let root = scratch("requests-default");
    let dir = plant_events(&root, "tg1", &[PLANTED_ASK]);

    for tail in [vec![], vec!["mine"], vec!["inbox"]] {
        let mut command = ae();
        // The test itself may run inside an ae pane; the product must not
        // inherit that pane's identity, or "no identity" is not what is tested.
        command.env_remove("TMUX_PANE");
        command.arg(ae::cli::REQUESTS).arg(&dir);
        command.args(&tail);
        let out = command.output().expect("the ae binary should run");

        assert_eq!(out.status.code(), Some(1), "{tail:?}: {:?}", out.status);
        assert!(
            out.stdout.is_empty(),
            "{tail:?}: the refusal precedes the header, so stdout stays empty"
        );
        let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
        assert_eq!(
            stderr,
            format!(
                "Error: could not detect current agent identity; outside an ae pane use: {} all\n",
                dir.join("requests").display()
            ),
            "{tail:?}"
        );
    }
}

#[test]
fn a_helper_surface_asked_wrong_exits_two_and_prints_nothing() {
    let root = scratch("requests-usage");
    let dir = plant_events(&root, "tg1", &[PLANTED_ASK]);
    let dir = dir.to_string_lossy().into_owned();

    let wrong: [Vec<&str>; 5] = [
        vec![ae::cli::REQUESTS],
        vec![ae::cli::REQUESTS, &dir, "bogus"],
        vec![ae::cli::REQUESTS, &dir, "all", "extra"],
        vec![ae::cli::EVENTS_TAIL],
        vec![ae::cli::EVENTS_TAIL, &dir, "extra"],
    ];
    for argv in wrong {
        let out = ae().args(&argv).output().expect("the ae binary should run");
        assert_eq!(out.status.code(), Some(2), "{argv:?}: {:?}", out.status);
        assert!(out.stdout.is_empty(), "{argv:?}: stdout must stay empty");
        assert!(
            !out.stderr.is_empty(),
            "{argv:?}: a usage error has to say something"
        );
    }
}

#[test]
fn an_unknown_requests_option_before_a_mode_word_is_the_token_the_usage_error_names() {
    // The option is what is wrong; the mode word after it is a valid operand and
    // must not be blamed in its place.
    let root = scratch("requests-unknown-option");
    let dir = plant_events(&root, "tg1", &[PLANTED_ASK]);
    let dir = dir.to_string_lossy().into_owned();
    for mode in ["mine", "inbox", "all"] {
        let argv = [ae::cli::REQUESTS, &dir, "--bogus", mode];
        let parsed = ae::cli::Request::parse(&argv.map(String::from));
        assert_eq!(
            parsed,
            ae::cli::Request::UsageError("--bogus".to_owned()),
            "{mode}"
        );
        assert_eq!(parsed.exit_code(), Some(2), "{mode}");
        let out = ae().args(argv).output().expect("the ae binary should run");
        assert_eq!(out.status.code(), Some(2), "{mode}: {:?}", out.status);
        assert!(out.stdout.is_empty(), "{mode}: stdout must stay empty");
        let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
        assert!(stderr.contains("--bogus"), "{mode}: {stderr}");
    }
}

#[test]
fn a_requests_summary_no_utf8_reading_takes_is_clipped_only_past_the_cap() {
    // `SUMMARY_CHARS` is what a row KEEPS: a summary at the cap is whole, the
    // first byte past it is cut and marked. Invalid UTF-8 takes the byte cutter.
    let summary_column = |len: usize| {
        let mut line = br#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","summary":""#
            .to_vec();
        line.extend(std::iter::repeat_n(0xff_u8, len));
        line.extend_from_slice(b"\"}\n");
        let table = ae::requests::table(
            &line,
            ae::requests::Mode::All,
            &ae::requests::Viewer::default(),
            ae::time::Timestamp::from_epoch(0),
        );
        let row = table
            .strip_suffix(b"\n")
            .and_then(|rows| rows.rsplit(|b| *b == b'\n').next());
        let row = row.expect("the table has a row");
        let start = row
            .iter()
            .position(|b| *b == 0xff)
            .expect("the summary is in the row");
        row[start..].to_vec()
    };
    assert_eq!(ae::requests::SUMMARY_CHARS, 160, "the cap this pins");
    assert_eq!(summary_column(160), vec![0xff; 160], "at the cap: whole");
    let mut cut = vec![0xff; 160];
    cut.extend_from_slice("…".as_bytes());
    assert_eq!(summary_column(161), cut, "one past the cap: cut and marked");
}

#[test]
fn the_underscore_spellings_are_commands_and_never_launch_candidates() {
    // Grammar is not narrowed by these two: a leading underscore is
    // not a legal session name, so nothing that WAS a launch candidate stopped
    // being one.
    for spelling in [ae::cli::REQUESTS, ae::cli::EVENTS_TAIL] {
        let out = ae()
            .arg(spelling)
            .output()
            .expect("the ae binary should run");
        let stderr = String::from_utf8(out.stderr).expect("stderr should be utf-8");
        assert!(
            !stderr.contains("start is not implemented"),
            "{spelling} reached the launcher: {stderr}"
        );
        assert_eq!(out.status.code(), Some(2), "{spelling}");
    }
    // And the ARGV help names them, so a shipped surface is discoverable.
    let help = ae::help_text();
    for spelling in [ae::cli::REQUESTS, ae::cli::EVENTS_TAIL] {
        assert!(help.contains(spelling), "help omits {spelling}: {help}");
    }
    // The human list is the other half of the same fact: it is what `--help`
    // prints, and it names the SESSION HELPERS rather than the entries.
    let out = ae()
        .arg("--help")
        .output()
        .expect("the ae binary should run");
    assert_eq!(
        String::from_utf8(out.stdout).expect("stdout should be utf-8"),
        ae::entry::HELP
    );
}

#[test]
fn events_tail_prints_its_opening_then_follows_what_is_appended() {
    // THE ONLY TEST OF THE FOLLOW. Everything else about this surface is a pure
    // function over bytes; the loop that keeps reading is not, and a monitor
    // pane that shows the replay and then goes deaf would pass every other
    // test in the tree.
    use std::io::Read as _;
    use std::sync::mpsc;
    use std::time::Duration;

    let root = scratch("events-tail-follow");
    let session = "tg1";
    let dir = plant_events(&root, session, &[PLANTED_ASK]);

    let mut opening = ae::events_tail::banner(session.as_bytes());
    opening.extend_from_slice(&ae::events_tail::replay(
        format!("{PLANTED_ASK}\n").as_bytes(),
    ));

    let appended = r#"{"ts":"2026-08-20T16:13:01Z","actor":"worker","action":"reply","target":"lead","ref":"ae-1","summary":"the appended answer"}"#;
    let followed = ae::events_tail::format_event(appended.as_bytes()).expect("an event line");

    let mut child = ae()
        .arg(ae::cli::EVENTS_TAIL)
        .arg(&dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the ae binary should start");
    let mut piped = child.stdout.take().expect("stdout was piped");

    // One reader thread for both reads, in order: the opening, then the follow
    // line.
    let (sender, receiver) = mpsc::channel();
    let want = (opening.len(), followed.len());
    std::thread::spawn(move || {
        let mut first = vec![0_u8; want.0];
        let opening_read = piped.read_exact(&mut first).map(|()| first);
        let _ = sender.send(opening_read);
        let mut second = vec![0_u8; want.1];
        let follow_read = piped.read_exact(&mut second).map(|()| second);
        let _ = sender.send(follow_read);
    });

    let got_opening = receiver.recv_timeout(Duration::from_secs(15));

    // THE APPEND IS TORN ON PURPOSE, and this is the part that matters most: a
    // writer is not atomic, so the follow WILL read a record mid-write.
    let (half, rest) = appended.split_at(appended.len() / 2);
    let open_for_append = || {
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("events.jsonl"))
    };
    let torn = open_for_append()
        .and_then(|mut file| std::io::Write::write_all(&mut file, half.as_bytes()));
    assert!(torn.is_ok(), "the first half should land");
    // Two poll intervals, so a follow that emits fragments has had every chance
    // to emit one before the record is finished.
    std::thread::sleep(Duration::from_millis(2_100));
    let completed = open_for_append()
        .and_then(|mut file| std::io::Write::write_all(&mut file, format!("{rest}\n").as_bytes()));
    assert!(completed.is_ok(), "the rest should land");

    // The poll interval is one second, so this waits for a real poll to notice.
    let got_follow = receiver.recv_timeout(Duration::from_secs(15));

    let killed = child.kill();
    let status = child.wait();
    let mut leftover = Vec::new();
    if let Some(mut errors) = child.stderr.take() {
        let _ = errors.read_to_end(&mut leftover);
    }

    let opening_bytes = got_opening
        .expect("the opening should arrive")
        .expect("and be complete");
    assert_eq!(
        String::from_utf8_lossy(&opening_bytes),
        String::from_utf8_lossy(&opening)
    );
    let follow_bytes = got_follow
        .expect("the appended record should be followed")
        .expect("and be complete");
    assert_eq!(
        String::from_utf8_lossy(&follow_bytes),
        String::from_utf8_lossy(&followed)
    );
    assert!(killed.is_ok(), "the follow was still running to be killed");
    assert!(status.is_ok());
    assert!(
        leftover.is_empty(),
        "this surface writes nothing to stderr — the frozen capture's \
         `Terminated: 15` was the SHELL's job notification, not ae's: {:?}",
        String::from_utf8_lossy(&leftover)
    );
}

// ---- tracked requests: ask / review -------------------------------------

/// A real isolated server with two stamped panes in one session, each pane
/// RECORDING what it receives, and the binary run as a helper would run it.
struct Tracked {
    scratch_dir: std::path::PathBuf,
    sock: std::path::PathBuf,
    dir: std::path::PathBuf,
    main: String,
    worker: String,
}

impl Tracked {
    fn new(tag: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let scratch_dir = OwnedScratch::root("tr", tag).keep();
        let sock = scratch_dir.join("sock");
        let session = format!("tr{tag}");
        let mut fixture = Self {
            scratch_dir: scratch_dir.clone(),
            sock,
            dir: scratch_dir.join("sessions").join(&session),
            main: String::new(),
            worker: String::new(),
        };
        // Each pane RECORDS what it is sent: `cat` appending to its own file.
        let recorder = |file: &str| format!("exec cat >> {}", scratch_dir.join(file).display());
        assert!(
            fixture
                .tmux(&[
                    "-f",
                    "/dev/null",
                    "new-session",
                    "-d",
                    "-x",
                    "400",
                    "-y",
                    "40",
                    "-s",
                    &session,
                    &recorder("received.main"),
                ])
                .0
        );
        assert!(
            fixture
                .tmux(&[
                    "split-window",
                    "-d",
                    "-t",
                    &session,
                    &recorder("received.worker")
                ])
                .0
        );
        let panes = observe(
            |args| fixture.tmux(args),
            &["list-panes", "-s", "-t", &session, "-F", "#{pane_id}"],
            Instant::now() + SETUP_WAIT,
            |panes| panes.lines().count() == 2,
        );
        let ids: Vec<&str> = panes.lines().collect();
        assert_eq!(ids.len(), 2, "{panes}");
        let (main, worker) = (ids[0].to_owned(), ids[1].to_owned());
        fixture.wait_for_recorder(&main);
        fixture.wait_for_recorder(&worker);
        for (pane, slot, agent) in [(&main, "main", "lead"), (&worker, "worker.0", "worker")] {
            assert!(
                fixture
                    .tmux(&["set-option", "-p", "-t", pane, "@ae_slot", slot])
                    .0
            );
            assert!(
                fixture
                    .tmux(&["set-option", "-p", "-t", pane, "@ae_agent", agent])
                    .0
            );
        }
        assert!(
            std::fs::create_dir_all(&fixture.dir).is_ok(),
            "a session dir"
        );
        // The meta records the socket the fixture's tmux runs on, as a real
        // launch does: target resolution reads this recorded selector (not the
        // caller's ambient server) and FAILS CLOSED without it, so a serverless
        // meta would be an unrealistic fixture, not a passing one.
        assert!(
            std::fs::write(
                fixture.dir.join("meta"),
                format!(
                    "session={session}\nseat.main=lead\nseat.worker.0=worker\ntmux_server_kind=socket\ntmux_server={}\n",
                    fixture.sock.display()
                ),
            )
            .is_ok(),
            "a meta file"
        );
        // The public `send` helper, stubbed. It prints a receipt as the real one
        // does: a tracked verb that falls back must not pass it on.
        let stub = r#"#!/bin/bash
here="$(cd "$(dirname "$0")" && pwd)"
printf '%s\n' "$1" >"$here/send.target"
printf '%s' "$2" >"$here/send.message"
env | grep -E '^(_AE_EVENT_ACTION|_AE_EVENT_REF|AE_SENDER_OVERRIDE)=' | LC_ALL=C sort >"$here/send.env"
exec printf 'send to %s (pane %%9): outcome: sent\n' "$1"
"#;
        assert!(
            std::fs::write(fixture.dir.join("send"), stub).is_ok(),
            "the stub send"
        );
        assert!(
            std::fs::set_permissions(
                fixture.dir.join("send"),
                std::fs::Permissions::from_mode(0o755),
            )
            .is_ok(),
            "an executable stub send"
        );
        fixture.main = main;
        fixture.worker = worker;
        fixture
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let server =
            ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(self.sock.clone()));
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch_dir)
    }

    /// Run `sub` as `pane` would (or with no pane at all), with `envs` added.
    fn run(
        &self,
        sub: &str,
        pane: Option<&str>,
        tail: &[&str],
        envs: &[(&str, &str)],
    ) -> (Option<i32>, String, String) {
        self.run_from(&self.sock, sub, pane, tail, envs)
    }

    /// Run a helper from a pane on `caller_socket`, while its target remains
    /// this fixture's recorded server.
    fn run_from(
        &self,
        caller_socket: &std::path::Path,
        sub: &str,
        pane: Option<&str>,
        tail: &[&str],
        envs: &[(&str, &str)],
    ) -> (Option<i32>, String, String) {
        let mut command = ae();
        command
            .env("TMUX", format!("{},0,0", caller_socket.display()))
            .env_remove("AE_SENDER_OVERRIDE")
            .env_remove("STUB_SEND_RC")
            .env_remove("STUB_RECORD")
            .arg(sub)
            .arg(&self.dir)
            .args(tail);
        match pane {
            Some(pane) => command.env("TMUX_PANE", pane),
            None => command.env_remove("TMUX_PANE"),
        };
        for (key, value) in envs {
            command.env(key, value);
        }
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// What the stubbed public `send` recorded: target, message, env lines.
    fn stub(&self) -> (String, String, String) {
        let read = |name: &str| std::fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        (read("send.target"), read("send.message"), read("send.env"))
    }

    /// What a pane RECEIVED, waiting briefly for `cat` to flush it.
    fn received(&self, which: &str) -> String {
        let path = self.scratch_dir.join(format!("received.{which}"));
        for _ in 0..80 {
            let seen = std::fs::read_to_string(&path).unwrap_or_default();
            if !seen.is_empty() {
                return seen;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        std::fs::read_to_string(&path).unwrap_or_default()
    }

    /// What a pane has received SO FAR, without waiting — for asserting that
    /// nothing arrived, where waiting would only be waiting.
    fn received_now(&self, which: &str) -> String {
        std::fs::read_to_string(self.scratch_dir.join(format!("received.{which}")))
            .unwrap_or_default()
    }

    /// Respawn a pane as a bare shell, leaving its stamps in place — a pane
    /// whose agent has DIED.
    fn kill_agent_in(&self, pane: &str) {
        assert!(self.tmux(&["respawn-pane", "-k", "-t", pane, "exec sh"]).0);
        pane_command(
            |args| self.tmux(args),
            pane,
            Instant::now() + PANE_WAIT,
            is_shell,
        );
    }

    /// The recovery record the last event points at, and its content.
    fn record(&self) -> (String, String) {
        let last = self.events().pop().unwrap_or_default();
        let path = last
            .split("\"body_file\":\"")
            .nth(1)
            .and_then(|tail| tail.split('"').next())
            .unwrap_or_default()
            .to_owned();
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        (path, content)
    }

    /// Wait until `pane`'s `cat` runs: a pane reads `tmux` until its child has
    /// exec'd, and anything typed before that is not recorded by a live tool.
    fn wait_for_recorder(&self, pane: &str) {
        pane_command(
            |args| self.tmux(args),
            pane,
            Instant::now() + PANE_WAIT,
            |command| command == "cat",
        );
    }

    /// A second session directory on this server whose only agent is a pane
    /// running a plain shell while the roster records `binary` for its seat —
    /// the shape the dead-pane guard exists for.
    fn dead_pane_session(&self, binary: &str) -> std::path::PathBuf {
        let session = "dead";
        assert!(
            self.tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                session,
                "exec sh"
            ])
            .0
        );
        let pane = first_pane(
            |args| self.tmux(args),
            &["-s", "-t", session],
            Instant::now() + SETUP_WAIT,
        );
        pane_command(
            |args| self.tmux(args),
            &pane,
            Instant::now() + PANE_WAIT,
            is_shell,
        );
        assert!(
            self.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"])
                .0
        );
        assert!(
            self.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "ghost"])
                .0
        );
        let dir = self.scratch_dir.join("sessions").join(session);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
        assert!(
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session={session}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=ghost\nagent_bin.main={binary}\n",
                    self.sock.display()
                ),
            )
            .is_ok(),
            "a meta file"
        );
        dir
    }

    /// A second live ae session on this fixture's server, with one stamped
    /// pane recording everything it receives.
    fn live_session(&self, session: &str, agent: &str) -> (std::path::PathBuf, String) {
        let received = format!("received.{session}");
        let recorder = format!("exec cat >> {}", self.scratch_dir.join(&received).display());
        assert!(
            self.tmux(&[
                "new-session",
                "-d",
                "-x",
                "400",
                "-y",
                "40",
                "-s",
                session,
                &recorder
            ])
            .0
        );
        let pane = first_pane(
            |args| self.tmux(args),
            &["-s", "-t", session],
            Instant::now() + SETUP_WAIT,
        );
        self.wait_for_recorder(&pane);
        assert!(
            self.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"])
                .0
        );
        assert!(
            self.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", agent])
                .0
        );
        let dir = self.scratch_dir.join("sessions").join(session);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
        assert!(
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session={session}\nseat.main={agent}\ntmux_server_kind=socket\ntmux_server={}\n",
                    self.sock.display()
                ),
            )
            .is_ok(),
            "a meta file"
        );
        (dir, pane)
    }

    fn forget(&self) {
        for name in ["send.target", "send.message", "send.env"] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        for which in ["main", "worker"] {
            // TRUNCATE, never unlink: the recorder holds the file open, so a
            // removed inode would take every later delivery with it and the
            // next assertion would read an empty file forever.
            let _ = std::fs::write(self.scratch_dir.join(format!("received.{which}")), "");
        }
    }

    fn events(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(ToOwned::to_owned)
            .collect()
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.scratch_dir);
    }
}

/// The request id the stub was handed, out of its recorded env.
fn event_ref(fx: &Tracked) -> String {
    let last = fx.events().pop().unwrap_or_default();
    last.split("\"ref\":\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap_or_else(|| panic!("the event carries a ref: {last:?}"))
        .to_owned()
}

/// One local and one remote live ae session for boundary integration tests.
fn boundary_fixture(
    tag: &str,
) -> (
    Tracked,
    String,
    std::path::PathBuf,
    String,
    std::path::PathBuf,
) {
    let fx = Tracked::new(tag);
    let remote_session = format!("tr{tag}_remote");
    let (remote_dir, remote_pane) = fx.live_session(&remote_session, "outside");
    let remote_received = fx.scratch_dir.join(format!("received.{remote_session}"));
    (fx, remote_session, remote_dir, remote_pane, remote_received)
}

/// The one stdout line a plain `send` prints for these fake panes: their input
/// box is unmodelled, so ae cannot prove the submit.
fn receipt(name: &str, pane: &str) -> String {
    format!("send to {name} (pane {pane}): outcome: uncertain\n")
}

/// [`receipt`] for the one stdout line a successful `reply` prints.
fn reply_receipt(name: &str, pane: &str) -> String {
    format!("reply to {name} (pane {pane}): outcome: uncertain\n")
}

/// The one stderr line of a direct helper whose submit these unmodelled panes
/// cannot prove: the row stands, and one command checks it.
fn submit_unknown(fx: &Tracked, what: &str, check: &str) -> String {
    let session = fx.dir.file_name().unwrap_or_default().to_string_lossy();
    format!(
        "ae: {what} recorded, its submit unknown. It may have landed. ae will not retry it. Do not resend. Check: ae '@{session}' {check}\n"
    )
}

/// [`submit_unknown`] for a `send` to `name`, addressed as `typed`.
fn send_unknown(fx: &Tracked, name: &str, typed: &str) -> String {
    submit_unknown(
        fx,
        &format!("send to {name}"),
        &format!("peek '{typed}' 40"),
    )
}

/// [`submit_unknown`] for the request `id` that `verb` opened.
fn asked_unknown(fx: &Tracked, verb: &str, id: &str) -> String {
    submit_unknown(fx, &format!("{verb} {id}"), "requests mine")
}

/// [`submit_unknown`] for a `reply` to request `id`.
fn reply_unknown(fx: &Tracked, id: &str) -> String {
    submit_unknown(fx, &format!("reply {id}"), "requests inbox")
}

/// The framed text a pane received, with the trailing newline the Enter added
/// stripped — what the core pasted, byte for byte.
fn pasted(fx: &Tracked, which: &str) -> String {
    let seen = fx.received(which);
    seen.strip_suffix('\n').unwrap_or(&seen).to_owned()
}

/// One refusal case: argv after the directory, extra env, the exit code, the
/// exact stderr.
type Refusal<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], Option<i32>, String);

fn is_request_id(id: &str, prefix: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 3
        && parts[0] == prefix
        && parts[1].len() == 16
        && parts[1].ends_with('Z')
        && parts[2].len() == 8
        && parts[2]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

#[test]
fn ask_composes_the_frozen_message_delivers_through_send_and_writes_the_slotted_event() {
    let fx = Tracked::new("ask");
    let asked = fx.run(
        ae::cli::ASK,
        Some(&fx.main),
        &["worker", "the", "question"],
        &[],
    );
    let events = fx.events();
    assert_eq!(events.len(), 1, "{events:?}");
    let id = event_ref(&fx);
    assert!(is_request_id(&id, "ae"), "{id}");
    assert_eq!(
        asked,
        (Some(0), format!("{id}\n"), asked_unknown(&fx, "ask", &id))
    );
    let reply_cmd = format!(
        "{}/reply --as \"worker\" \"{id}\" \"<your reply>\"",
        fx.dir.display()
    );
    let message = ae::tracked::compose(
        ae::tracked::Kind::Ask,
        &id,
        "lead",
        "the question",
        &reply_cmd,
    );
    assert!(message.starts_with(&format!(
        "REQUEST {id} from lead: the question\n\nReply only with: "
    )));
    // THE TARGET GOT IT, framed by the core from the pane's own stamp — the
    // envelope leads, the composed request follows, byte for byte.
    assert_eq!(
        pasted(&fx, "worker"),
        format!("⟦ae:msg from lead⟧\n{message}"),
        "the worker pane received the framed request"
    );
    assert!(
        fx.received_now("main").is_empty(),
        "and the asker's own pane received nothing"
    );
    let (body_file, stored) = fx.record();
    assert!(
        body_file.starts_with(
            &fx.dir
                .join("messages")
                .join(format!("{id}.ask."))
                .display()
                .to_string()
        ) && std::path::Path::new(&body_file)
            .extension()
            .is_some_and(|ext| ext == "txt"),
        "the record is named for the request and the action: {body_file}"
    );
    assert_eq!(
        stored,
        format!("⟦ae:msg from lead⟧\n{message}"),
        "the record is the delivered text, not the message as typed"
    );
    assert!(
        events[0].ends_with(&format!(
            "\"actor\":\"lead\",\"action\":\"ask\",\"target\":\"worker\",\"ref\":\"{id}\",\"actor_slot\":\"main\",\"actor_session\":\"trask\",\"target_slot\":\"worker.0\",\"target_session\":\"trask\",\"summary\":\"the question\",\"body_file\":\"{body_file}\",\"schema_version\":1}}"
        )),
        "{}",
        events[0]
    );
    assert!(events[0].starts_with("{\"ts\":\""), "{}", events[0]);
    // And the core's own requests surface reads it back as pending.
    let listed = fx.run(ae::cli::REQUESTS, Some(&fx.main), &["all"], &[]);
    assert_eq!(listed.0, Some(0), "{listed:?}");
    assert!(
        listed.1.contains("pending") && listed.1.contains(&id) && listed.1.contains("worker"),
        "{listed:?}"
    );
}

/// The asker learns its request id from the helper itself: an `ask` or a
/// `review` that opened a request prints exactly that id on stdout, and the
/// core's own `requests` lists the same id as pending.
#[test]
fn a_delivered_ask_or_review_prints_the_id_requests_lists_as_pending() {
    let fx = Tracked::new("aid");
    for (helper, from, to, prefix) in [
        (ae::cli::ASK, &fx.main, "worker", "ae"),
        (ae::cli::REVIEW, &fx.worker, "lead", "review"),
    ] {
        let (code, stdout, stderr) = fx.run(helper, Some(from), &[to, "the", "question"], &[]);
        let id = event_ref(&fx);
        let verb = helper.trim_start_matches('_');
        assert_eq!(
            (code, stderr),
            (Some(0), asked_unknown(&fx, verb, &id)),
            "{helper}"
        );
        assert!(is_request_id(&id, prefix), "{id}");
        assert_eq!(
            stdout,
            format!("{id}\n"),
            "{helper}: one line, the id alone"
        );
        let listed = requests_all(&fx);
        assert!(
            listed
                .lines()
                .any(|line| line.contains(&id) && line.contains("pending")),
            "requests lists {id} as pending: {listed}"
        );
    }
}

/// The REQUEST half of the retire rule, against the writer that really records
/// one: `ask` runs for real here, and what it wrote is what the reader judges.
///
/// The point of driving the helper rather than composing the line is that the
/// rule depends on the tracked writer recording BOTH halves of its target's
/// routing key. A fixture that builds the event itself cannot notice the writer
/// dropping one, so it would pin nothing. Drop `target_session` in
/// `src/l2_model/tracked.rs` and the retire below stops closing this request.
#[test]
fn a_retired_seat_closes_the_request_the_real_ask_writer_recorded() {
    let fx = Tracked::new("zomb");
    let asked = fx.run(
        ae::cli::ASK,
        Some(&fx.main),
        &["worker", "still", "there"],
        &[],
    );
    let id = event_ref(&fx);
    assert_eq!(
        asked,
        (Some(0), format!("{id}\n"), asked_unknown(&fx, "ask", &id))
    );

    let open = ae::session::SessionRead::open(&fx.dir).expect("the log reads");
    assert_eq!(
        open.pending.len(),
        1,
        "the ask is waiting: {:?}",
        open.events
    );
    let recorded = fx.events();
    assert_eq!(recorded.len(), 1, "{recorded:?}");

    // The seat gives up. `retire` refuses a launch seat, so the record is
    // planted rather than run; the RETIRE writer's own shape is pinned where it
    // can be run, in `spawn.rs`.
    let gave_up = concat!(
        r#"{"ts":"2026-08-27T07:11:12Z","actor":"lead","action":"retire","#,
        r#""target":"worker","target_slot":"worker.0","summary":"tool=claude"}"#,
    );
    let mut log = recorded.join("\n");
    log.push('\n');
    log.push_str(gave_up);
    log.push('\n');
    assert!(
        std::fs::write(fx.dir.join("events.jsonl"), &log).is_ok(),
        "the ledger takes the retire"
    );

    // THE RULE, over what the writer actually wrote. This assertion is the pin:
    // it fails on a writer that stops recording the key, before any assertion
    // about the recorded text does.
    let closed = ae::session::SessionRead::open(&fx.dir).expect("the log reads");
    assert!(
        closed.pending.is_empty(),
        "the retire closed the request this writer recorded. The ask as RECORDED: {}",
        recorded[0],
    );
    assert!(
        recorded[0].contains(r#""target_slot":"worker.0""#)
            && recorded[0].contains(r#""target_session":"trzomb""#),
        "and that is because the writer recorded both halves of the key: {}",
        recorded[0],
    );
}

#[test]
fn review_carries_its_instructions_and_every_target_spelling_resolves_as_the_helper_does() {
    let fx = Tracked::new("rev");
    let reviewed = fx.run(
        ae::cli::REVIEW,
        Some(&fx.worker),
        &["lead", "look", "at", "x"],
        &[],
    );
    let id = event_ref(&fx);
    assert!(is_request_id(&id, "review"), "{id}");
    assert_eq!(
        reviewed,
        (
            Some(0),
            format!("{id}\n"),
            asked_unknown(&fx, "review", &id)
        )
    );
    let message = pasted(&fx, "main");
    assert!(
        message.starts_with(&format!(
            "⟦ae:msg from worker⟧\nREVIEW REQUEST {id} from worker: look at x\n\n{}\n\nReply only with: ",
            ae::tracked::REVIEW_INSTRUCTIONS
        )),
        "{message}"
    );
    assert!(
        message.ends_with(&format!(
            "\n\nReply only with: {}/reply --as \"lead\" \"{id}\" \"<your review>\"",
            fx.dir.display()
        )),
        "{message}"
    );
    let events = fx.events();
    assert!(
        events[0].contains(&format!("\"actor\":\"worker\",\"action\":\"review\",\"target\":\"lead\",\"ref\":\"{id}\",\"actor_slot\":\"worker.0\",\"actor_session\":\"trrev\",\"target_slot\":\"main\",\"target_session\":\"trrev\",")),
        "{}",
        events[0]
    );

    // THE THREE SPELLINGS OF ONE PANE, plus its id.
    for (spelling, expected, pane) in [
        (fx.main.clone(), "lead", "main"),
        ("lead".to_owned(), "lead", "main"),
        ("trrev:lead".to_owned(), "lead", "main"),
        ("@trrev:lead".to_owned(), "lead", "main"),
        ("@trrev:worker".to_owned(), "worker", "worker"),
    ] {
        fx.forget();
        let sent = fx.run(ae::cli::ASK, Some(&fx.worker), &[&spelling, "q"], &[]);
        assert_eq!(sent.0, Some(0), "{spelling}: {sent:?}");
        let last = fx.events().pop().unwrap_or_default();
        assert!(
            last.contains(&format!("\"target\":\"{expected}\"")),
            "{spelling}: {last}"
        );
        assert!(
            !fx.received_now(pane).is_empty(),
            "{spelling}: the {pane} pane received nothing"
        );
    }
}

#[test]
fn a_request_that_does_not_resolve_or_is_refused_leaves_no_event_and_no_paste() {
    let fx = Tracked::new("ref");
    let cases: [Refusal<'_>; 8] = [
        // The resolver has no alias-only or bare-name arm, so an alias
        // addresses nothing.
        (
            &["cl", "q"],
            &[],
            Some(1),
            "Error: agent 'cl' not found in session 'trref'\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
        // One colon and no `@` is now a CROSS-SESSION address, so an
        // alias-shaped target names a session that does not exist.
        (
            &["cl:lead", "q"],
            &[],
            Some(1),
            "Error: session 'cl' not found\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
        (
            &["nobody", "q"],
            &[],
            Some(1),
            "Error: agent 'nobody' not found in session 'trref'\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
        (
            &["@nosuch:lead", "q"],
            &[],
            Some(1),
            "Error: session 'nosuch' not found\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
        (
            &["@nosuch", "q"],
            &[],
            Some(1),
            "Error: cross-session target must be @session:agent, got '@nosuch'\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
        (
            &["worker", " ", "\t"],
            &[],
            Some(1),
            ae::tracked::refusal("ask"),
        ),
        (&["worker"], &[], Some(2), ae::tracked::ASK_USAGE.to_owned()),
        (&[], &[], Some(2), ae::tracked::ASK_USAGE.to_owned()),
    ];
    for (tail, envs, code, stderr) in cases {
        fx.forget();
        let out = fx.run(ae::cli::ASK, Some(&fx.main), tail, envs);
        assert_eq!(out, (code, String::new(), stderr), "{tail:?}");
        assert!(
            fx.events().is_empty(),
            "{tail:?}: an event was written: {:?}",
            fx.events()
        );
        assert!(
            fx.received_now("worker").is_empty() && fx.received_now("main").is_empty(),
            "{tail:?}: something was pasted"
        );
    }
    // A DEAD TARGET is refused before anything is stored or pasted: the pane's
    // foreground is a shell while the roster expects a real binary there.
    fx.forget();
    let dead = fx.dead_pane_session("claude");
    let out = ae()
        .env("TMUX", format!("{},0,0", fx.sock.display()))
        .env("TMUX_PANE", &fx.main)
        .arg(ae::cli::ASK)
        .arg(&dead)
        .args(["--cross-session", "ghost", "q"])
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr,
        "ae: send to ghost REFUSED — target pane is a shell, not a running agent (the agent process is gone). Nothing pasted; a stray Enter would EXECUTE the message as a shell command. Re-launch the agent, then re-send.\n",
        "the frozen refusal, verbatim"
    );
    assert!(
        !dead.join("events.jsonl").exists(),
        "a refused delivery records nothing"
    );
    assert!(
        !dead.join("messages").exists(),
        "and stores nothing: the guard is BEFORE the body store"
    );
}

/// Whether `text` names the `send` helper as a word of its own, not as part of "sender".
pub(crate) fn names_send(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "send")
}

#[test]
fn askfirst_no_identity_is_refused_before_any_input() {
    let fx = Tracked::new("idn");
    for (helper, verb) in [(ae::cli::ASK, "ask"), (ae::cli::REVIEW, "review")] {
        // An unknown name too: who asks is settled before where it goes.
        for target in ["worker", "telegram:42", "nobody"] {
            let (code, stdout, stderr) = fx.run(helper, None, &[target, "raw", "body"], &[]);
            let case = format!("{verb} {target}: {stderr}");
            assert_eq!((code, stdout.as_str()), (Some(1), ""), "{case}");
            assert_eq!(stderr.lines().count(), 1, "one sentence: {case}");
            assert!(stderr.contains(&format!("{verb} REFUSED")), "{case}");
            assert!(stderr.contains("identity"), "why: {case}");
            assert!(stderr.contains("needs no answer"), "{case}");
            assert!(names_send(&stderr), "{case}");
            assert_eq!(
                fx.stub(),
                (String::new(), String::new(), String::new()),
                "no send in its place: {case}"
            );
            assert!(fx.events().is_empty(), "{case}");
            assert!(!fx.dir.join("messages").exists(), "no body kept: {case}");
            assert!(fx.received_now("worker").is_empty(), "{case}");
        }
    }
}

#[test]
fn external_and_override_senders_are_event_only_or_slotless() {
    let fx = Tracked::new("ext");
    // An external sink: no paste, no body file, the event with the literal
    // target and the caller's slot.
    fx.forget();
    let external = fx.run(ae::cli::ASK, Some(&fx.main), &["telegram:42", "hello"], &[]);
    assert_eq!(
        external,
        (Some(0), format!("{}\n", event_ref(&fx)), String::new())
    );
    assert!(
        fx.received_now("worker").is_empty() && fx.stub().0.is_empty(),
        "an event-only sink is delivered to nobody"
    );
    let events = fx.events();
    assert_eq!(events.len(), 1);
    assert!(
        events[0].contains(
            "\"actor\":\"lead\",\"action\":\"ask\",\"target\":\"telegram:42\",\"ref\":\"ae-"
        ) && events[0].ends_with(
            "\"actor_slot\":\"main\",\"actor_session\":\"trext\",\"summary\":\"hello\",\"schema_version\":1}"
        ),
        "{}",
        events[0]
    );

    // AE_SENDER_OVERRIDE: the actor is the override, slotless, and it is what
    // the ENVELOPE the core pastes names too.
    fx.forget();
    let bridged = fx.run(
        ae::cli::REVIEW,
        Some(&fx.main),
        &["worker", "from", "the", "bridge"],
        &[("AE_SENDER_OVERRIDE", "bridge")],
    );
    let id = event_ref(&fx);
    // No slot is recorded, so `mine` would never list it: the check is `all`.
    assert_eq!(
        bridged,
        (
            Some(0),
            format!("{id}\n"),
            submit_unknown(&fx, &format!("review {id}"), "requests all")
        )
    );
    assert!(requests_all(&fx).contains(&id), "the check shows {id}");
    let message = pasted(&fx, "worker");
    assert!(
        message.starts_with("⟦ae:msg from bridge⟧\nREVIEW REQUEST review-")
            && message.contains(" from bridge: from the bridge\n"),
        "{message}"
    );
    let events = fx.events();
    assert_eq!(events.len(), 2);
    assert!(
        events[1].contains(
            "\"actor\":\"bridge\",\"action\":\"review\",\"target\":\"worker\",\"ref\":\"review-"
        ) && events[1].contains("\",\"actor_session\":\"trext\",\"target_slot\":\"worker.0\",")
            && !events[1].contains("actor_slot"),
        "{}",
        events[1]
    );
}

// ---- tracked requests: reply ---------------------------------------------

/// An `ask` from the main pane to the worker: its request id.
fn ask_from_main(fx: &Tracked, body: &str) -> String {
    let asked = fx.run(ae::cli::ASK, Some(&fx.main), &["worker", body], &[]);
    let id = event_ref(fx);
    assert!(is_request_id(&id, "ae"), "{id}");
    assert_eq!(
        asked,
        (Some(0), format!("{id}\n"), asked_unknown(fx, "ask", &id))
    );
    fx.forget();
    id
}

/// Append one hand-written event line — a request the core did not create.
fn append_event(fx: &Tracked, line: &str) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(fx.dir.join("events.jsonl"))
        .unwrap_or_else(|why| panic!("the ledger should open: {why}"));
    writeln!(file, "{line}").unwrap_or_else(|why| panic!("the ledger should append: {why}"));
}

/// The core's own `requests all`, as the main pane sees it.
fn requests_all(fx: &Tracked) -> String {
    let (code, view, stderr) = fx.run(ae::cli::REQUESTS, Some(&fx.main), &["all"], &[]);
    assert_eq!(code, Some(0), "{stderr}");
    view
}

#[test]
fn reply_routes_to_the_asker_by_stored_slot_records_the_frozen_event_and_closes_the_request() {
    let fx = Tracked::new("rp");
    let session = "trrp";
    let id = ask_from_main(&fx, "the question");
    // The asker is renamed AFTER the ask: the reply must reach the pane
    // holding the stored slot under its CURRENT name, never the stale one.
    assert!(
        fx.tmux(&["set-option", "-p", "-t", &fx.main, "@ae_agent", "renamed"])
            .0
    );
    assert!(ae::meta::rewrite(&fx.dir, "seat.main", Some("renamed")).is_ok());
    let replied = fx.run(
        ae::cli::REPLY,
        Some(&fx.worker),
        &[&id, "the", "answer"],
        &[],
    );
    assert_eq!(
        replied,
        (
            Some(0),
            reply_receipt("renamed", &fx.main),
            reply_unknown(&fx, &id)
        )
    );
    let message = format!("[{id}] the answer");
    // Routed by SLOT to the pane's CURRENT name, and framed with the VERIFIED
    // sender — the slot check decided who this reply is from, so the envelope
    // takes its answer rather than the caller's environment.
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from worker⟧\n{message}")
    );
    let events = fx.events();
    assert_eq!(events.len(), 2, "{events:?}");
    let (body_file, stored) = fx.record();
    assert!(
        body_file.starts_with(
            &fx.dir
                .join("messages")
                .join(format!("{id}.reply."))
                .display()
                .to_string()
        ),
        "{body_file}"
    );
    assert!(
        events[1].ends_with(&format!(
            "\"actor\":\"worker\",\"action\":\"reply\",\"target\":\"renamed\",\"ref\":\"{id}\",\"actor_slot\":\"worker.0\",\"actor_session\":\"{session}\",\"target_slot\":\"main\",\"target_session\":\"{session}\",\"summary\":\"the answer\",\"body_file\":\"{body_file}\",\"schema_version\":1}}"
        )),
        "{}",
        events[1]
    );
    assert_eq!(
        stored,
        format!("⟦ae:msg from worker⟧\n{message}"),
        "the reply keeps its own recovery file"
    );
    let view = requests_all(&fx);
    assert!(
        view.contains("replied") && view.contains(&id) && view.contains("the answer"),
        "the core's requests view closes it with the reply's text: {view}"
    );
    // --as is DISPLAY only: it names the actor, and a disagreement with the
    // stored name is a warning after the slot has been verified.
    let id2 = ask_from_main(&fx, "again");
    fx.forget();
    let as_reply = fx.run(
        ae::cli::REPLY,
        Some(&fx.worker),
        &["--as", "stale", &id2, "ok"],
        &[],
    );
    assert_eq!(
        as_reply,
        (
            Some(0),
            reply_receipt("renamed", &fx.main),
            format!(
                "Warning: --as 'stale' != stored target name 'worker' (name is advisory; slot verified)\n{}",
                reply_unknown(&fx, &id2)
            )
        )
    );
    let events = fx.events();
    assert!(
        events[3].contains("\"actor\":\"stale\",\"action\":\"reply\",\"target\":\"renamed\""),
        "{}",
        events[3]
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from stale⟧\n[{id2}] ok"),
        "the envelope names the --as identity, as the event does"
    );
}

#[test]
fn the_verified_sender_overwrites_an_override_inherited_from_the_caller() {
    // The verified sender is set AFTER the slot check; a caller's own override
    // must not survive into the entry, where it would become the provenance
    // envelope.
    let fx = Tracked::new("rv");
    let id = ask_from_main(&fx, "q");
    let poisoned = fx.run(
        ae::cli::REPLY,
        Some(&fx.worker),
        &[&id, "clean"],
        &[("AE_SENDER_OVERRIDE", "spoof")],
    );
    assert_eq!(
        poisoned,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            reply_unknown(&fx, &id)
        )
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from worker⟧\n[{id}] clean"),
        "the pane's verified identity envelopes it, not the inherited one"
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains("\"actor\":\"worker\",\"action\":\"reply\"") && !last.contains("spoof"),
        "{last}"
    );
    // A `--as` reply carries the --as identity, which is also what the event
    // names — the two never disagree.
    let id2 = ask_from_main(&fx, "again");
    fx.forget();
    let as_reply = fx.run(
        ae::cli::REPLY,
        Some(&fx.worker),
        &["--as", "worker", &id2, "ok"],
        &[("AE_SENDER_OVERRIDE", "spoof")],
    );
    assert_eq!(
        as_reply,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            reply_unknown(&fx, &id2)
        )
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from worker⟧\n[{id2}] ok"),
        "an inherited override never reaches the envelope"
    );
}

type ReplyCase<'a> = (Option<&'a str>, Vec<&'a str>, Option<i32>, String);

#[test]
fn a_reply_is_refused_exactly_and_pastes_nothing_when_the_pane_or_the_body_is_wrong() {
    let fx = Tracked::new("rr");
    let session = "trrr";
    let id = ask_from_main(&fx, "q");
    let slot_error = format!(
        "Error: request '{id}' is assigned to slot 'worker.0'@'{session}', current pane is slot 'main'@'{session}'\n"
    );
    let cases: Vec<ReplyCase<'_>> = vec![
        (Some(&fx.main), vec![&id, "x"], Some(1), slot_error.clone()),
        (
            Some(&fx.main),
            vec!["--as", "worker", &id, "x"],
            Some(1),
            slot_error,
        ),
        (
            None,
            vec![&id, "x"],
            Some(1),
            format!(
                "Error: request '{id}' is assigned to slot 'worker.0'@'{session}', current pane is slot 'none'@''\n"
            ),
        ),
        (
            Some(&fx.worker),
            vec![&id, "  "],
            Some(1),
            ae::tracked::refusal("reply"),
        ),
        (
            Some(&fx.worker),
            vec![&id],
            Some(2),
            ae::reply::USAGE.to_owned(),
        ),
        (
            Some(&fx.worker),
            vec!["--as", "worker", &id],
            Some(2),
            ae::reply::USAGE.to_owned(),
        ),
    ];
    for (pane, tail, code, stderr) in cases {
        fx.forget();
        let out = fx.run(ae::cli::REPLY, pane, &tail, &[]);
        assert_eq!(out, (code, String::new(), stderr), "{tail:?}");
        assert!(
            fx.received_now("main").is_empty(),
            "{tail:?}: something was pasted"
        );
        assert_eq!(fx.events().len(), 1, "{tail:?}: an event was written");
    }
    // A REFUSED delivery leaves the request OPEN: the asker's agent has died
    // and its pane dropped to a shell, so the reply is refused before it is
    // stored and no reply is recorded.
    fx.forget();
    std::fs::write(
        fx.dir.join("meta"),
        format!(
            "session={session}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=lead\nagent_bin.main=claude\n",
            fx.sock.display()
        ),
    )
    .expect("a meta naming the seat's binary");
    fx.kill_agent_in(&fx.main);
    let refused = fx.run(ae::cli::REPLY, Some(&fx.worker), &[&id, "late"], &[]);
    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(
        refused.2.starts_with("ae: send to lead REFUSED —"),
        "{refused:?}"
    );
    assert_eq!(fx.events().len(), 1);
    assert!(requests_all(&fx).contains("pending"));
}

/// The question reaches the pane before its row reaches the journal, so an answer may be
/// faster than the row. The row comes through the journal's own lock: an answer that waits
/// while it holds that lock never sees it.
#[test]
fn askfirst_an_answer_finds_a_row_that_lands_one_second_after_it_started() {
    for (verb, action, tag) in [
        (ae::cli::REPLY, "reply", "late-r"),
        (ae::cli::ACCEPT, "accept", "late-a"),
    ] {
        let fx = Tracked::new(tag);
        ask_from_main(&fx, "an earlier question");
        let earlier = fx.events();
        let id = ask_from_main(&fx, "a question answered at once");
        let row = fx.events().pop().expect("the opening");
        std::fs::write(
            fx.dir.join("events.jsonl"),
            format!("{}\n", earlier.join("\n")),
        )
        .expect("the journal before the row");
        let (code, stdout, stderr) = std::thread::scope(|scope| {
            let answer = scope.spawn(|| fx.run(verb, Some(&fx.worker), &[&id, "at once"], &[]));
            std::thread::sleep(std::time::Duration::from_secs(1));
            assert!(!answer.is_finished(), "{action}: gave up within a second");
            ae::store::open(&fx.dir)
                .append_event(&format!("{row}\n"))
                .expect("the journal is free while an answer waits");
            answer.join().expect("the answer ran")
        });
        assert_eq!(code, Some(0), "{action}: {stdout}{stderr}");
        let events = fx.events();
        assert_eq!(events.len(), 3, "{action}: one record: {events:?}");
        assert!(
            events[2].contains(&format!("\"action\":\"{action}\""))
                && events[2].contains(&format!("\"ref\":\"{id}\"")),
            "{action}: {events:?}"
        );
        if action == "reply" {
            assert_eq!(
                pasted(&fx, "main"),
                format!("⟦ae:msg from worker⟧\n[{id}] at once")
            );
        }
    }
}

#[test]
fn askfirst_an_id_that_never_comes_is_refused_and_nothing_is_sent() {
    let fx = Tracked::new("unk");
    ask_from_main(&fx, "another question");
    let before = fx.events();
    for verb in [ae::cli::REPLY, ae::cli::ACCEPT] {
        let started = Instant::now();
        let (code, stdout, stderr) = fx.run(verb, Some(&fx.worker), &["ae-lost", "text"], &[]);
        // The exact budget is pinned on a fake clock in `reply.rs`. Here each verb proves that
        // it waits at all; the upper bound leaves room for a loaded host.
        let took = started.elapsed().as_secs();
        assert!((2..15).contains(&took), "{verb}: {took} s: {stderr}");
        assert_eq!((code, stdout.as_str()), (Some(1), ""), "{verb}: {stderr}");
        assert_eq!(stderr.lines().count(), 1, "{verb}: {stderr}");
        assert!(stderr.contains("'ae-lost'"), "{verb}: {stderr}");
        assert!(stderr.contains("not found"), "{verb}: {stderr}");
        assert!(
            ["here", "this session"]
                .iter()
                .any(|scope| stderr.contains(scope)),
            "{verb}: only this journal was read: {stderr}"
        );
        assert!(names_send(&stderr), "{verb}: {stderr}");
        // The other question of the same seat is no guess at the sender.
        assert!(!stderr.contains("lead"), "{verb}: {stderr}");
        assert_eq!(fx.events(), before, "{verb}: nothing recorded");
        assert_eq!(fx.stub().0, "", "{verb}: nothing sent");
        assert!(fx.received_now("main").is_empty(), "{verb}: nothing pasted");
    }
    // A withdrawal is the asker's own: it has no text for anybody.
    let withdrawn = fx.run(
        ae::cli::WITHDRAW,
        Some(&fx.main),
        &["ae-lost", "reason"],
        &[],
    );
    let journal = fx.dir.join("events.jsonl");
    assert_eq!(
        withdrawn,
        (
            Some(1),
            String::new(),
            format!(
                "Error: request id 'ae-lost' not found in {}\n",
                journal.display()
            )
        )
    );
}

#[test]
fn a_pre_migration_row_name_matches_with_the_frozen_errors_and_is_answered_at_the_stored_name() {
    // A row with no routing members name-matches and is answered at the stored
    // name, because there is no slot to route by.
    let fx = Tracked::new("ro");
    append_event(
        &fx,
        r#"{"ts":"2026-01-01T00:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"ae-old-1","summary":"old"}"#,
    );
    let old_cases: Vec<ReplyCase<'_>> = vec![
        (
            Some(&fx.worker),
            vec!["--as", "x:y", "ae-old-1", "x"],
            Some(1),
            "Error: override agent 'x:y' does not match assigned target 'worker'\n".to_owned(),
        ),
        (
            Some(&fx.main),
            vec!["ae-old-1", "x"],
            Some(1),
            "Error: request 'ae-old-1' is assigned to 'worker', current pane is 'lead'\n"
                .to_owned(),
        ),
        (
            None,
            vec!["ae-old-1", "x"],
            Some(1),
            "Error: could not detect current agent identity; rerun with --as 'worker' from the assigned agent context\n".to_owned(),
        ),
    ];
    for (pane, tail, code, stderr) in old_cases {
        fx.forget();
        let out = fx.run(ae::cli::REPLY, pane, &tail, &[]);
        assert_eq!(out, (code, String::new(), stderr), "{tail:?}");
        assert!(
            fx.received_now("main").is_empty(),
            "{tail:?}: something was pasted"
        );
    }
    fx.forget();
    let old = fx.run(ae::cli::REPLY, Some(&fx.worker), &["ae-old-1", "seen"], &[]);
    assert_eq!(
        old,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            submit_unknown(&fx, "reply ae-old-1", "requests all")
        )
    );
    // No slot is recorded, so no `inbox` would list it: the check is `all`.
    assert!(
        requests_all(&fx).contains("ae-old-1"),
        "the check shows the answered request"
    );
    assert_eq!(
        pasted(&fx, "main"),
        "⟦ae:msg from worker⟧\n[ae-old-1] seen",
        "the stored name, no slot to route by"
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains(
            "\"actor\":\"worker\",\"action\":\"reply\",\"target\":\"lead\",\"ref\":\"ae-old-1\",\"actor_slot\":\"worker.0\",\"actor_session\":\"trro\",\"summary\":\"seen\""
        ) && !last.contains("target_slot"),
        "{last}"
    );
}

#[test]
fn a_bash_shaped_request_is_consumed_a_pane_less_asker_is_answered_event_only_and_a_follow_up_is_noted()
 {
    let fx = Tracked::new("rb");
    // The event member order an external `ask` writer produces.
    let id = "ae-20260827T100000Z-0badf00d";
    append_event(
        &fx,
        &format!(
            r#"{{"ts":"2026-08-27T10:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"{id}","actor_slot":"main","actor_session":"trrb","target_slot":"worker.0","target_session":"trrb","summary":"bash asked","body_file":"/nonexistent"}}"#
        ),
    );
    let replied = fx.run(ae::cli::REPLY, Some(&fx.worker), &[id, "done"], &[]);
    assert_eq!(
        replied,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            reply_unknown(&fx, id)
        )
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from worker⟧\n[{id}] done"),
        "routed by the bash-stored slot"
    );
    assert!(
        fx.events()[1].contains(&format!(
            "\"actor\":\"worker\",\"action\":\"reply\",\"target\":\"lead\",\"ref\":\"{id}\",\"actor_slot\":\"worker.0\",\"actor_session\":\"trrb\",\"target_slot\":\"main\",\"target_session\":\"trrb\",\"summary\":\"done\""
        )),
        "{}",
        fx.events()[1]
    );
    assert!(requests_all(&fx).contains("replied"));
    // A follow-up is delivered and recorded, and said so — never refused.
    fx.forget();
    let again = fx.run(ae::cli::REPLY, Some(&fx.worker), &[id, "and", "more"], &[]);
    assert_eq!(
        again,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            format!(
                "Note: request '{id}' already has a reply on file; delivering this one as a follow-up\n{}",
                reply_unknown(&fx, id)
            )
        )
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from worker⟧\n[{id}] and more")
    );
    assert_eq!(fx.events().len(), 3);
    // An asker with no pane — a bridge naming itself through
    // AE_SENDER_OVERRIDE — is answered as a sink:
    // the event, nothing pasted, no body file.
    let bridged = "ae-20260827T100001Z-0badf00e";
    append_event(
        &fx,
        &format!(
            r#"{{"ts":"2026-08-27T10:00:01Z","actor":"telegram:42","action":"ask","target":"worker","ref":"{bridged}","target_slot":"worker.0","target_session":"trrb","summary":"from the bridge"}}"#
        ),
    );
    fx.forget();
    let to_bridge = fx.run(ae::cli::REPLY, Some(&fx.worker), &[bridged, "hello"], &[]);
    assert_eq!(
        to_bridge,
        (
            Some(0),
            "reply to telegram:42: outcome: recorded\n".to_owned(),
            String::new()
        )
    );
    assert!(
        fx.received_now("main").is_empty() && fx.received_now("worker").is_empty(),
        "nothing is pasted to a sink"
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.ends_with(&format!(
            "\"actor\":\"worker\",\"action\":\"reply\",\"target\":\"telegram:42\",\"ref\":\"{bridged}\",\"actor_slot\":\"worker.0\",\"actor_session\":\"trrb\",\"summary\":\"hello\",\"schema_version\":1}}"
        )),
        "{last}"
    );
    assert!(requests_all(&fx).contains("from the bridge") || requests_all(&fx).contains("hello"));
}

#[test]
fn a_reply_to_each_ae_handover_asker_is_recorded_and_pastes_nothing() {
    let fx = Tracked::new("ae3");
    for (n, asker) in [
        ("c", "ae:compact:u1"),
        ("r", "ae:reboot:u1"),
        ("s", "ae:seats:u1"),
    ] {
        let id = format!("ae-20260827T100001Z-0badf00{n}");
        append_event(
            &fx,
            &format!(
                r#"{{"ts":"2026-08-27T10:00:01Z","actor":"{asker}","action":"ask","target":"worker","ref":"{id}","target_slot":"worker.0","target_session":"trae3","summary":"handover"}}"#
            ),
        );
        fx.forget();
        let replied = fx.run(ae::cli::REPLY, Some(&fx.worker), &[&id, "done"], &[]);
        let said = format!("reply to {asker}: outcome: recorded\n");
        assert_eq!(replied, (Some(0), said, String::new()), "{asker}");
        assert!(
            fx.received_now("main").is_empty() && fx.received_now("worker").is_empty(),
            "nothing is pasted to {asker}"
        );
        let last = fx.events().pop().unwrap_or_default();
        assert!(
            last.contains(&format!("\"target\":\"{asker}\",\"ref\":\"{id}\"")),
            "{asker}: {last}"
        );
    }
}

// ---- the public send ------------------------------------------------------

#[test]
fn send_pastes_through_the_entry_and_records_the_one_frozen_event() {
    let fx = Tracked::new("sp");
    let sent = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["worker", "hello", "there"],
        &[],
    );
    assert_eq!(
        sent,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    assert_eq!(
        pasted(&fx, "worker"),
        "⟦ae:msg from lead⟧\nhello there",
        "the framed text reached the pane"
    );
    let events = fx.events();
    assert_eq!(events.len(), 1, "{events:?}");
    let (body_file, stored) = fx.record();
    assert!(
        body_file.starts_with(&fx.dir.join("messages").join("msg-").display().to_string())
            && body_file.contains(".send.")
            && std::path::Path::new(&body_file)
                .extension()
                .is_some_and(|ext| ext == "txt"),
        "no ref: the record is stamped, not named for one — {body_file}"
    );
    assert_eq!(stored, "⟦ae:msg from lead⟧\nhello there");
    assert!(
        events[0].ends_with(&format!(
            "\"actor\":\"lead\",\"action\":\"send\",\"target\":\"worker\",\"summary\":\"⟦ae:msg from lead⟧ hello there\",\"body_file\":\"{body_file}\",\"schema_version\":1}}"
        )),
        "a plain send carries no routing members, as the frozen emitter writes it: {}",
        events[0]
    );
    // A request id in the text is the event's ref and names the recovery file.
    fx.forget();
    let noted = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["worker", "[ae-1]", "noted"],
        &[],
    );
    assert_eq!(
        noted,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains("\"action\":\"send\",\"target\":\"worker\",\"ref\":\"ae-1\",\"summary\":\"⟦ae:msg from lead⟧ [ae-1] noted\",\"body_file\":")
            && last.contains("/ae-1.send."),
        "{last}"
    );
    // A pane id resolves to that pane's stamp: the event names the agent, and
    // the pane still gets the text.
    fx.forget();
    let by_id = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &[&fx.worker, "by", "id"],
        &[],
    );
    assert_eq!(
        by_id,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", &fx.worker)
        )
    );
    assert_eq!(pasted(&fx, "worker"), "⟦ae:msg from lead⟧\nby id");
    let last = fx.events().pop().unwrap_or_default();
    assert!(last.contains("\"target\":\"worker\""), "{last}");
    // The cross-session spelling of this session resolves to the same pane.
    fx.forget();
    let spelled = fx.run(ae::cli::SEND, Some(&fx.main), &["@trsp:worker", "hi"], &[]);
    assert_eq!(
        spelled,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "@trsp:worker")
        )
    );
    assert_eq!(pasted(&fx, "worker"), "⟦ae:msg from lead⟧\nhi");
    let last = fx.events().pop().unwrap_or_default();
    assert!(last.contains("\"target\":\"worker\""), "{last}");
}

#[test]
fn send_resolves_a_repeated_pane_id_only_on_the_callers_server() {
    let fx = Tracked::new("two-server-sender");
    let caller_socket = fx.scratch_dir.join("caller.sock");
    let caller_server =
        ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(caller_socket.clone()));
    let mut create = ae::tmux::server_args(&caller_server);
    create.extend(
        [
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-s",
            "caller-a",
        ]
        .map(ToOwned::to_owned),
    );
    let (created, caller_pane) = run_tmux(&create, &fx.scratch_dir);
    assert!(created, "the caller server must come up");
    let caller_pane = caller_pane.trim().to_owned();
    assert_eq!(
        caller_pane, fx.main,
        "the regression requires the same pane id on both servers"
    );
    for (option, value) in [("@ae_slot", "main"), ("@ae_agent", "caller-a")] {
        let mut mark = ae::tmux::server_args(&caller_server);
        mark.extend(["set-option", "-p", "-t", &caller_pane, option, value].map(ToOwned::to_owned));
        assert!(run_tmux(&mark, &fx.scratch_dir).0, "stamp caller pane");
    }
    let caller_dir = fx.scratch_dir.join("sessions").join("caller-a");
    assert!(
        std::fs::create_dir_all(&caller_dir).is_ok(),
        "the caller session dir"
    );
    assert!(
        std::fs::write(
            caller_dir.join("meta"),
            format!(
                "session=caller-a\ntmux_server_kind=socket\ntmux_server={}\n",
                caller_socket.display()
            ),
        )
        .is_ok(),
        "the caller session meta"
    );

    let sent = fx.run_from(
        &caller_socket,
        ae::cli::SEND,
        Some(&caller_pane),
        &["--cross-session", "worker", "from", "server", "a"],
        &[],
    );

    let mut kill = ae::tmux::server_args(&caller_server);
    kill.push("kill-server".to_owned());
    let _ = run_tmux(&kill, &fx.scratch_dir);
    assert_eq!(
        sent,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    assert_eq!(
        pasted(&fx, "worker"),
        "⟦ae:msg from @caller-a:caller-a⟧\nfrom server a"
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains("\"actor\":\"@caller-a:caller-a\"") && !last.contains("\"actor\":\"lead\""),
        "caller identity came from its own server: {last}"
    );
}

#[test]
fn cross_session_helpers_refuse_without_authority() {
    let (fx, remote_session, remote_dir, remote_pane, remote_received) =
        boundary_fixture("boundary_refusal");
    let target = format!("@{remote_session}:outside");
    let canonical = format!("{remote_session}:outside");
    let pane_target = remote_pane.clone();

    for (helper, typed, body) in [
        (ae::cli::SEND, target.as_str(), "send refused"),
        (ae::cli::ASK, canonical.as_str(), "ask refused"),
        (ae::cli::REVIEW, pane_target.as_str(), "review refused"),
        (ae::cli::INTERRUPT, target.as_str(), "interrupt refused"),
    ] {
        let before = fx.events().len();
        let refused = fx.run(helper, Some(&fx.main), &[typed, body], &[]);
        assert_eq!(refused.0, Some(1), "{helper}: {refused:?}");
        assert_eq!(
            refused.2,
            format!(
                "ae: {} to {canonical} (typed {typed}) REFUSED — another ae session; pass --cross-session to send there\n",
                helper.trim_start_matches('_')
            )
        );
        let events = fx.events();
        assert_eq!(events.len(), before + 1, "{helper}: {events:?}");
        assert!(
            events.last().is_some_and(|event| {
                event.contains("\"action\":\"refused\"")
                    && event.contains(&format!("\"target\":\"{canonical}\""))
                    && !event.contains("\"cross_session\"")
            }),
            "{helper}: {events:?}"
        );
        assert!(
            std::fs::read_to_string(&remote_received)
                .unwrap_or_default()
                .is_empty(),
            "{helper}: a refused body reached the target"
        );
        assert!(
            !remote_dir.join("events.jsonl").exists(),
            "{helper}: a refusal reached the target ledger"
        );
    }

    let before = fx.events().len();
    let missing = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &[&format!("@{remote_session}:nobody"), "x"],
        &[],
    );
    assert_eq!(
        missing,
        (
            Some(1),
            String::new(),
            format!(
                "Error: agent 'nobody' not found in session '{remote_session}'; its roster is outside\nae: Nothing pasted. ae queued nothing.\n"
            )
        )
    );
    assert_eq!(fx.events().len(), before, "resolution precedes refusal");
}

/// #281: `--cross-session` typed AFTER the recipient is message text, not the
/// flag, so the delivery is still refused (no new access decision) — but the
/// refusal must say where the flag counts instead of telling the caller to
/// pass the flag they just passed.
#[test]
fn a_cross_session_flag_after_the_recipient_is_refused_naming_its_position() {
    let (fx, remote_session, remote_dir, remote_pane, remote_received) =
        boundary_fixture("boundary_late");
    let target = format!("@{remote_session}:outside");
    let canonical = format!("{remote_session}:outside");
    let pane_target = remote_pane.clone();

    for (helper, typed, argv_tail) in [
        (
            ae::cli::SEND,
            target.as_str(),
            vec!["--cross-session", "late send"],
        ),
        (
            ae::cli::SEND,
            target.as_str(),
            vec!["late send", "--cross-session"],
        ),
        (
            ae::cli::ASK,
            canonical.as_str(),
            vec!["--cross-session", "late ask"],
        ),
        (
            ae::cli::REVIEW,
            pane_target.as_str(),
            vec!["--cross-session", "late review"],
        ),
        (
            ae::cli::INTERRUPT,
            target.as_str(),
            vec!["--cross-session", "stop"],
        ),
        (ae::cli::INTERRUPT, target.as_str(), vec!["--cross-session"]),
    ] {
        let before = fx.events().len();
        let mut argv = vec![typed];
        argv.extend(argv_tail.iter().copied());
        let refused = fx.run(helper, Some(&fx.main), &argv, &[]);
        let name = helper.trim_start_matches('_');
        assert_eq!(refused.0, Some(1), "{helper} {argv:?}: {refused:?}");
        assert_eq!(
            refused.2,
            format!(
                "ae: {name} to {canonical} (typed {typed}) REFUSED — another ae session; --cross-session counts only before the recipient: {name} --cross-session {typed} …\n"
            ),
            "{helper} {argv:?}"
        );
        let events = fx.events();
        assert_eq!(events.len(), before + 1, "{helper} {argv:?}: {events:?}");
        assert!(
            events.last().is_some_and(|event| {
                event.contains("\"action\":\"refused\"") && !event.contains("\"cross_session\"")
            }),
            "{helper} {argv:?}: {events:?}"
        );
        assert!(
            std::fs::read_to_string(&remote_received)
                .unwrap_or_default()
                .is_empty(),
            "{helper} {argv:?}: a refused body reached the target"
        );
        assert!(
            !remote_dir.join("events.jsonl").exists(),
            "{helper} {argv:?}: a refusal reached the target ledger"
        );
    }
}

#[test]
fn authorized_cross_session_deliveries_are_mirrored_to_both_ledgers() {
    let (fx, remote_session, remote_dir, remote_pane, remote_received) =
        boundary_fixture("boundary_allowed");
    let target = format!("@{remote_session}:outside");
    let sent = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["--cross-session", &target, "authorized send"],
        &[],
    );
    assert_eq!(
        sent,
        (
            Some(0),
            receipt(&target, &remote_pane),
            send_unknown(&fx, &target, &target)
        )
    );
    assert_eq!(
        std::fs::read_to_string(&remote_received).unwrap_or_default(),
        "⟦ae:msg from @trboundary_allowed:lead⟧\nauthorized send\n"
    );
    let caller_send = fx.events().last().cloned().unwrap_or_default();
    let remote_send = std::fs::read_to_string(remote_dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(caller_send, remote_send, "the event is mirrored verbatim");
    assert!(
        caller_send.contains("\"cross_session\":true"),
        "{caller_send}"
    );

    assert!(std::fs::write(&remote_received, "").is_ok());
    let reviewed = fx.run(
        ae::cli::REVIEW,
        Some(&fx.main),
        &["--cross-session", &target, "review this"],
        &[],
    );
    assert_eq!(reviewed.0, Some(0), "{reviewed:?}");
    let caller_review = fx.events().last().cloned().unwrap_or_default();
    let remote_review = std::fs::read_to_string(remote_dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned();
    assert!(
        caller_review.contains("\"action\":\"review\"")
            && caller_review.contains("\"cross_session\":true"),
        "{caller_review}"
    );
    assert_eq!(caller_review, remote_review);

    assert!(std::fs::write(&remote_received, "").is_ok());
    let interrupted = fx.run(
        ae::cli::INTERRUPT,
        Some(&fx.main),
        &["--cross-session", &target, "change direction"],
        &[],
    );
    assert_eq!(interrupted, (Some(0), String::new(), String::new()));
    let interrupted_body = std::fs::read_to_string(&remote_received).unwrap_or_default();
    assert_eq!(
        interrupted_body,
        format!(
            "\u{1b}{}\nchange direction\n",
            ae::provenance::interrupt("lead")
        ),
        "the escape cancels first; the body follows under the control-action marker, never the peer envelope"
    );
    let caller_interrupt = fx.events().last().cloned().unwrap_or_default();
    let remote_interrupt = std::fs::read_to_string(remote_dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned();
    assert!(
        caller_interrupt.contains("\"action\":\"interrupt\"")
            && caller_interrupt.contains("\"cross_session\":true"),
        "{caller_interrupt}"
    );
    assert_eq!(caller_interrupt, remote_interrupt);
}

#[test]
fn same_session_send_is_unchanged() {
    let fx = Tracked::new("boundary_same");
    let same = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["worker", "still local"],
        &[],
    );
    assert_eq!(
        same,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    assert_eq!(pasted(&fx, "worker"), "⟦ae:msg from lead⟧\nstill local");
    assert!(
        !fx.events()
            .last()
            .unwrap_or(&String::new())
            .contains("\"cross_session\""),
        "same-session send changed shape"
    );
}

#[test]
fn cross_session_request_can_be_replied_to_without_a_flag() {
    let (fx, remote_session, remote_dir, remote_pane, _remote_received) =
        boundary_fixture("boundary_reply");
    let target = format!("@{remote_session}:outside");
    let asked = fx.run(
        ae::cli::ASK,
        Some(&fx.main),
        &["--cross-session", &target, "answer me"],
        &[],
    );
    assert_eq!(asked.0, Some(0), "{asked:?}");
    let id = event_ref(&fx);
    let opening = fx.events().last().cloned().unwrap_or_default();
    assert!(opening.contains("\"cross_session\":true"), "{opening}");
    assert!(
        std::fs::read_to_string(remote_dir.join("events.jsonl"))
            .unwrap_or_default()
            .contains(&format!("\"ref\":\"{id}\"")),
        "the target ledger lacks the opening request"
    );

    fx.forget();
    let replied = fx.run(
        ae::cli::REPLY,
        Some(&remote_pane),
        &[&id, "cross-session answer"],
        &[],
    );
    assert_eq!(
        replied,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            reply_unknown(&fx, &id)
        )
    );
    assert_eq!(
        pasted(&fx, "main"),
        format!("⟦ae:msg from @{remote_session}:outside⟧\n[{id}] cross-session answer")
    );
    let reply = fx.events().last().cloned().unwrap_or_default();
    let remote_events =
        std::fs::read_to_string(remote_dir.join("events.jsonl")).unwrap_or_default();
    assert!(reply.contains("\"action\":\"reply\"") && reply.contains("\"cross_session\":true"));
    assert_eq!(
        remote_events.lines().last().unwrap_or_default(),
        reply,
        "reply needs no flag and is mirrored"
    );
}

#[test]
fn boundary_follows_the_actual_caller_not_the_helper_path() {
    let (fx, _remote_session, remote_dir, remote_pane, _remote_received) =
        boundary_fixture("boundary_caller");
    let canonical = "trboundary_caller:worker";
    let remote_events =
        std::fs::read_to_string(remote_dir.join("events.jsonl")).unwrap_or_default();
    // The caller boundary follows the pane on the actual `$TMUX` socket, not
    // the helper path. A remote pane invoking this session's helper cannot
    // turn its target into a same-session delivery by choosing that path.
    fx.forget();
    let caller_before = remote_events.lines().count();
    let target_before = fx.events().len();
    let refused = fx.run(
        ae::cli::SEND,
        Some(&remote_pane),
        &["worker", "helper path bypass"],
        &[],
    );
    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert_eq!(
        refused.2,
        format!(
            "ae: send to {canonical} (typed worker) REFUSED — another ae session; pass --cross-session to send there\n"
        )
    );
    assert_eq!(fx.events().len(), target_before, "target ledger changed");
    assert!(
        fx.received_now("worker").is_empty(),
        "helper-path bypass reached target"
    );
    let remote_events =
        std::fs::read_to_string(remote_dir.join("events.jsonl")).unwrap_or_default();
    assert_eq!(remote_events.lines().count(), caller_before + 1);
    assert!(
        remote_events.lines().last().is_some_and(|event| {
            event.contains("\"action\":\"refused\"")
                && event.contains(&format!("\"target\":\"{canonical}\""))
        }),
        "{remote_events}"
    );
}

#[test]
fn send_carries_the_frozen_event_fields_from_the_environment_and_the_override_to_the_envelope() {
    let fx = Tracked::new("ss");
    // The shape `ae cancel` execs the helper under.
    let cancel = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["worker", "withdrawn:", "--digest-only"],
        &[
            ("AE_SENDER_OVERRIDE", "lead"),
            ("_AE_EVENT_ACTION", "cancel"),
            ("_AE_EVENT_REF", "ae-9"),
            ("_AE_EVENT_SUMMARY", "withdrawn"),
            ("_AE_EVENT_ACTOR_SLOT", "main"),
            ("_AE_EVENT_ACTOR_SESSION", "trss"),
            ("_AE_EVENT_TARGET_SLOT", "worker.0"),
            ("_AE_EVENT_TARGET_SESSION", "trss"),
        ],
    );
    assert_eq!(cancel, (Some(0), String::new(), String::new()));
    assert_eq!(
        pasted(&fx, "worker"),
        "⟦ae:msg from lead⟧\nwithdrawn: --digest-only",
        "the explicit override is the envelope's name"
    );
    let events = fx.events();
    let (body_file, _) = fx.record();
    assert!(
        body_file.contains("/ae-9.cancel."),
        "the action and ref name the record: {body_file}"
    );
    assert!(
        events[0].ends_with(&format!(
            "\"actor\":\"lead\",\"action\":\"cancel\",\"target\":\"worker\",\"ref\":\"ae-9\",\"actor_slot\":\"main\",\"actor_session\":\"trss\",\"target_slot\":\"worker.0\",\"target_session\":\"trss\",\"summary\":\"withdrawn\",\"body_file\":\"{body_file}\",\"schema_version\":1}}"
        )),
        "{}",
        events[0]
    );
    // A pane-less caller naming itself, as the telegram bridge does.
    fx.forget();
    let bridged = fx.run(
        ae::cli::SEND,
        None,
        &["worker", "from", "the", "bridge"],
        &[("AE_SENDER_OVERRIDE", "telegram:42")],
    );
    assert_eq!(
        bridged,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    assert_eq!(
        pasted(&fx, "worker"),
        "⟦ae:msg from telegram:42⟧\nfrom the bridge"
    );
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains("\"actor\":\"telegram:42\",\"action\":\"send\",\"target\":\"worker\",\"summary\":\"⟦ae:msg from telegram:42⟧ from the bridge\""),
        "{last}"
    );
    // A pane-less caller with no name at all: the EVENT says `human`, the
    // ENVELOPE says `unverified`.
    fx.forget();
    let nobody = fx.run(ae::cli::SEND, None, &["worker", "anon"], &[]);
    assert_eq!(
        nobody,
        (
            Some(0),
            receipt("worker", &fx.worker),
            send_unknown(&fx, "worker", "worker")
        )
    );
    assert_eq!(pasted(&fx, "worker"), "⟦ae:msg from unverified⟧\nanon");
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.contains("\"actor\":\"human\",\"action\":\"send\""),
        "{last}"
    );
}

#[test]
fn send_refuses_exactly_records_nothing_on_a_failed_delivery_and_names_the_gap_after_a_confirmed_one()
 {
    let fx = Tracked::new("sr");
    let cases: Vec<ReplyCase<'_>> = vec![
        (Some(&fx.main), vec![], Some(2), ae::send::USAGE.to_owned()),
        (
            Some(&fx.main),
            vec!["worker"],
            Some(2),
            ae::send::USAGE.to_owned(),
        ),
        (
            Some(&fx.main),
            vec!["worker", "  "],
            Some(1),
            ae::tracked::refusal("send"),
        ),
        (
            Some(&fx.main),
            vec!["nobody", "x"],
            Some(1),
            "Error: agent 'nobody' not found in session 'trsr'; its roster is lead, worker\nae: Nothing pasted. ae queued nothing.\n".to_owned(),
        ),
    ];
    for (pane, tail, code, stderr) in cases {
        fx.forget();
        let out = fx.run(ae::cli::SEND, pane, &tail, &[]);
        assert_eq!(out, (code, String::new(), stderr), "{tail:?}");
        assert!(
            fx.received_now("worker").is_empty(),
            "{tail:?}: something was pasted"
        );
        assert!(fx.events().is_empty(), "{tail:?}: an event was written");
    }
    // A DEAD TARGET: refused, nothing stored, nothing recorded.
    fx.forget();
    let dead = fx.dead_pane_session("claude");
    let out = ae()
        .env("TMUX", format!("{},0,0", fx.sock.display()))
        .env("TMUX_PANE", &fx.main)
        .arg(ae::cli::SEND)
        .arg(&dead)
        .args(["--cross-session", "ghost", "late"])
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).starts_with("ae: send to ghost REFUSED —"),
        "{out:?}"
    );
    assert!(!dead.join("events.jsonl").exists());
    // An external sink: the event, nothing pasted, no body file.
    fx.forget();
    let sink = fx.run(ae::cli::SEND, Some(&fx.main), &["telegram:42", "hi"], &[]);
    assert_eq!(
        sink,
        (
            Some(0),
            "send to telegram:42: outcome: recorded\n".to_owned(),
            String::new()
        )
    );
    assert!(fx.received_now("worker").is_empty());
    let last = fx.events().pop().unwrap_or_default();
    assert!(
        last.ends_with(
            "\"actor\":\"lead\",\"action\":\"send\",\"target\":\"telegram:42\",\"summary\":\"hi\",\"schema_version\":1}"
        ),
        "{last}"
    );
}

#[test]
fn a_confirmed_delivery_whose_event_cannot_be_written_is_reported_as_that_gap() {
    let fx = Tracked::new("sg");
    // A ledger that cannot be appended to: a directory in its place.
    std::fs::create_dir_all(fx.dir.join("events.jsonl"))
        .expect("a directory in the ledger's place");
    let gap = fx.run(ae::cli::SEND, Some(&fx.main), &["worker", "delivered"], &[]);
    assert_eq!(gap.0, Some(1), "{gap:?}");
    assert!(
        gap.2
            .starts_with("ae: send to worker was delivered but its event was not emitted: "),
        "{gap:?}"
    );
    assert_eq!(
        pasted(&fx, "worker"),
        "⟦ae:msg from lead⟧\ndelivered",
        "the paste happened, once, before the gap"
    );
}

/// `_AE_EVENT_ACTION=chat` takes the emitter's chat arm on both paths:
/// the summary keeps its newlines and tabs and is capped at 3500 characters,
/// neither flattened nor cut at 200 — on the pane path the record's envelope
/// line stays a line of its own.
#[test]
fn a_chat_send_keeps_its_lines_and_its_own_cap_on_the_pane_and_at_the_sink() {
    let fx = Tracked::new("chat");
    let line = "x".repeat(120);
    let payload = format!("first {line}\nsecond\tline {line}\nthird");
    let pane = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["worker", payload.as_str()],
        &[("_AE_EVENT_ACTION", "chat")],
    );
    assert_eq!(pane, (Some(0), String::new(), String::new()));
    let events = fx.events();
    assert_eq!(events.len(), 1, "{events:?}");
    let expected = format!(
        "\"action\":\"chat\",\"target\":\"worker\",\"summary\":\"⟦ae:msg from lead⟧\\nfirst {line}\\nsecond\\tline {line}\\nthird\",\"body_file\":"
    );
    assert!(events[0].contains(&expected), "{}", events[0]);
    fx.forget();
    let over = format!("{payload}\n{}", "y".repeat(3600));
    let sink = fx.run(
        ae::cli::SEND,
        Some(&fx.main),
        &["telegram:42", over.as_str()],
        &[("_AE_EVENT_ACTION", "chat")],
    );
    assert_eq!(sink, (Some(0), String::new(), String::new()));
    assert!(
        fx.received_now("worker").is_empty(),
        "a sink pastes nothing"
    );
    let last = fx.events().pop().unwrap_or_default();
    let kept = 3500 - payload.chars().count() - 1;
    let expected = format!(
        "\"actor\":\"lead\",\"action\":\"chat\",\"target\":\"telegram:42\",\"summary\":\"first {line}\\nsecond\\tline {line}\\nthird\\n{}\",\"schema_version\":1}}",
        "y".repeat(kept)
    );
    assert!(
        last.ends_with(&expected),
        "3500 characters, lines kept: {}…",
        &last[..last.len().min(160)]
    );
}

#[test]
fn the_telegram_daemon_entry_names_what_it_actually_needs_and_never_stutters() {
    // Two presentation defects a unit test cannot see, both found by running
    // the binary: the shared missing-operand line told a machine-global entry
    // to supply a SESSION meta directory, and the startup refusal printed
    // "telegram: telegram:" because the error type already names its subsystem.
    let missing = ae().arg("_telegram-run").output().expect("the binary runs");
    assert_eq!(missing.status.code(), Some(2));
    let said = String::from_utf8_lossy(&missing.stderr);
    assert_eq!(
        said.trim_end(),
        "ae: _telegram-run needs an ae home directory"
    );
    assert!(
        String::from_utf8_lossy(&missing.stdout).is_empty(),
        "a diagnostic must not reach stdout (SC-022)"
    );

    // And the per-session entries keep the phrase that is right for THEM.
    let watchdog = ae().arg("_watchdog-run").output().expect("the binary runs");
    assert_eq!(
        String::from_utf8_lossy(&watchdog.stderr).trim_end(),
        "ae: _watchdog-run needs a session meta directory"
    );

    // A startup refusal: one "telegram:", named once, with the path that is
    // wrong and nothing else.
    let empty = OwnedScratch::root("tg", "entry");
    let refused = ae()
        .arg("_telegram-run")
        .arg(&empty)
        .output()
        .expect("the binary runs");
    assert_eq!(refused.status.code(), Some(1));
    let refusal = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refusal.starts_with("ae: telegram: unreadable config "),
        "{refusal}"
    );
    assert_eq!(refusal.matches("telegram:").count(), 1, "{refusal}");
    std::fs::remove_dir_all(&empty).ok();
}

/// The exit code, stdout and stderr of one run.
type Ran = (Option<i32>, String, String);

/// The `ae next` fixture: a real isolated server holding two ae-marked
/// sessions, one wanting a human louder than the other.
struct NextFixture {
    root: std::path::PathBuf,
    scratch: std::path::PathBuf,
    socket: std::path::PathBuf,
    hot_pane: String,
}

impl NextFixture {
    /// Build it.
    #[allow(
        clippy::expect_used,
        reason = "a fixture that cannot build must panic where it broke, not later"
    )]
    fn plant(tag: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("cli", tag).keep();
        // `<scratch>/tmux-<uid>/default` — the exact path a bare `tmux` derives
        // from `$TMUX_TMPDIR`, so pointing that at the scratch directory makes
        // THIS server the ambient one.
        let uid = std::os::unix::fs::MetadataExt::uid(
            &std::fs::metadata(&scratch).expect("the scratch directory exists"),
        );
        let socket_dir = scratch.join(format!("tmux-{uid}"));
        std::fs::create_dir_all(&socket_dir).expect("a socket directory");
        // tmux refuses a socket directory anyone else can reach — "has unsafe
        // permissions" — so the fixture makes it exactly as private as the one
        // tmux would have made for itself.
        std::fs::set_permissions(
            &socket_dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("a private socket directory");
        let socket = socket_dir.join("default");
        let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(socket.clone()));
        let tmux = |tail: &[&str]| {
            let mut args = ae::tmux::server_args(&server);
            args.extend(tail.iter().map(|arg| (*arg).to_owned()));
            run_tmux(&args, &scratch)
        };

        let root = scratch.join("home");
        std::fs::create_dir_all(root.join("sessions")).expect("a scratch state root");
        let pane_of = |name: &str, roster: &str| {
            assert!(
                tmux(&["-f", "/dev/null", "new-session", "-d", "-s", name]).0,
                "creating {name} must succeed"
            );
            assert!(tmux(&["set-environment", "-t", name, "AE_SESSION", name]).0);
            let (_, pane) = tmux(&["display-message", "-p", "-t", name, "#{pane_id}"]);
            let pane = pane.trim().to_owned();
            assert!(pane.starts_with('%'), "a pane id, got {pane:?}");
            assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"]).0);
            assert!(tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "lead"]).0);
            let dir = root.join("sessions").join(name);
            std::fs::create_dir_all(&dir).expect("a session directory");
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session={name}\nmode=local\nseat.main=lead\nprofile.main=cl\n{roster}\
                     tmux_server_kind=socket\ntmux_server={}\n",
                    socket.display()
                ),
            )
            .expect("a meta file");
            pane
        };

        let hot_pane = pane_of("nx-hot", "seat.worker.0=gone\nprofile.worker.0=cl\n");
        pane_of("nx-mild", "");
        std::fs::write(
            root.join("sessions").join("nx-mild").join("events.jsonl"),
            "{\"ts\":\"2026-08-27T08:00:00Z\",\"actor\":\"lead\",\"action\":\"state\",\
             \"ref\":\"blocked\",\"actor_slot\":\"main\",\"actor_session\":\"nx-mild\"}\n",
        )
        .expect("a planted ledger");

        Self {
            root,
            scratch,
            socket,
            hot_pane,
        }
    }

    /// `ae <tail>` against this fixture's state root, with `env` applied.
    #[allow(
        clippy::expect_used,
        reason = "a lane that cannot run the product binary must say so where it failed"
    )]
    fn run(&self, tail: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String, String) {
        let mut command = ae();
        // A developer running this suite from inside tmux must not lend the
        // product their own server: every tmux fact here is the fixture's.
        command
            .env("AE_HOME", &self.root)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(tail);
        for (key, value) in env {
            command.env(key, value);
        }
        let out = command.output().expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// One tmux command on this fixture's own server; its output.
    fn tmux(&self, tail: &[&str]) -> String {
        let server =
            ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(self.socket.clone()));
        let mut args = ae::tmux::server_args(&server);
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        let (ok, out) = run_tmux(&args, &self.scratch);
        assert!(ok, "SETUP: {tail:?}: {out}");
        out.trim().to_owned()
    }

    /// Give the roster seat `gone` of `nx-hot` a pane of its own; the pane's id.
    fn second_seat(&self) -> String {
        let split = [
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            "nx-hot",
        ];
        let pane = self.tmux(&split);
        for (option, value) in [("@ae_slot", "worker.0"), ("@ae_agent", "gone")] {
            self.tmux(&["set-option", "-p", "-t", &pane, option, value]);
        }
        pane
    }

    /// The watchdog's own mark on `pane`: it read an empty input box.
    fn reads_screen_of(&self, pane: &str) {
        self.tmux(&["set-option", "-p", "-t", pane, "@ae_observed", "idle"]);
    }

    /// The `observed:unknown` rows of `ae list`, then what `next`, `jump` and the filter say.
    fn answers_of_nobody(&self) -> (usize, Ran, Ran, Ran) {
        let rows = self.run(&["list"], &[]).1;
        (
            rows.matches("observed:unknown").count(),
            self.run(&["next"], &[]),
            self.run(&["jump"], &[]),
            self.run(&["list", "--needs-attn"], &[]),
        )
    }

    /// `$TMUX` as tmux itself writes it, pointing at this fixture's server so
    /// the product's BARE `tmux` is addressing it and no other.
    fn tmux_env(&self) -> String {
        format!("{},1,0", self.socket.display())
    }

    fn tear_down(&self) {
        let server =
            ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(self.socket.clone()));
        let mut args = ae::tmux::server_args(&server);
        args.push("kill-server".to_owned());
        let _ = run_tmux(&args, &self.scratch);
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

#[test]
fn next_names_the_top_running_session_needing_attention_under_both_spellings() {
    let fixture = NextFixture::plant("pick");
    let next = fixture.run(&["next"], &[]);
    let jump = fixture.run(&["jump"], &[]);
    fixture.tear_down();

    assert_eq!(next.0, Some(0), "{next:?}");
    assert_eq!(
        next.1, "nx-hot  attn:dead  rank:6  gone\n",
        "severity beats the fresher blocked session, and the line names the \
         agent that raised the reason: {next:?}"
    );
    assert!(next.2.is_empty(), "{next:?}");
    assert_eq!(jump, next, "`jump` is the same command, not a near-alias");
}

#[test]
fn next_refuses_when_no_running_session_needs_a_human() {
    // The whole fixture minus what makes either session ask for anything: the
    // roster seat gets its pane, and the blocked declaration goes. Two seats of
    // one session keep a count of seats apart from a count of sessions.
    let fixture = NextFixture::plant("quiet");
    let second = fixture.second_seat();
    std::fs::write(
        fixture.root.join("sessions").join("nx-hot").join("meta"),
        format!(
            "session=nx-hot\nmode=local\nseat.main=lead\nprofile.main=cl\n\
             seat.worker.0=gone\nprofile.worker.0=cl\n\
             tmux_server_kind=socket\ntmux_server={}\n",
            fixture.socket.display()
        ),
    )
    .expect("a rewritten meta");
    std::fs::remove_file(
        fixture
            .root
            .join("sessions")
            .join("nx-mild")
            .join("events.jsonl"),
    )
    .expect("the planted ledger goes");
    // No watchdog has read a screen yet. Then it reads one seat after the other (firsthourfix194).
    let mut told = vec![fixture.answers_of_nobody()];
    for pane in ["nx-mild", &fixture.hot_pane, &second] {
        fixture.reads_screen_of(pane);
        told.push(fixture.answers_of_nobody());
    }
    fixture.tear_down();

    let unread = |seats: &str| {
        format!("No confirmed requests. ae could not check {seats}. Run ae list for details.\n")
    };
    for ((rows, next, jump, list), (seats, answer, listed)) in told.iter().zip([
        (3, unread("3 seats"), unread("3 seats")),
        (2, unread("2 seats"), unread("2 seats")),
        (1, unread("1 seat"), unread("1 seat")),
        (
            0,
            "no running session needs attention.\n".to_owned(),
            "No running sessions need your attention.\n".to_owned(),
        ),
    ]) {
        assert_eq!(*rows, seats, "SETUP: the rows of ae list");
        assert_eq!(next.0, Some(1), "non-zero so it composes: {next:?}");
        assert!(next.1.is_empty(), "the refusal is never stdout: {next:?}");
        assert_eq!(next.2, format!("ae next: {answer}"));
        assert_eq!(jump, next, "`jump` is the same command, not a near-alias");
        assert_eq!((list.0, &list.1), (Some(0), &listed), "{list:?}");
    }
}

#[test]
fn the_next_argv_is_answered_before_any_session_is_looked_at() {
    // A state root that holds NOTHING: `--help` and a refused word must still
    // answer, and must not degrade into the unavailable `1`.
    let help = ae()
        .env_clear()
        .env("AE_HOME", "/nonexistent/ae")
        .args(["next", "--help"])
        .output()
        .expect("the ae binary should run");
    assert_eq!(help.status.code(), Some(0), "{:?}", help.status);
    assert!(help.stdout.is_empty(), "frozen wrote the usage to stderr");
    let expected = [
        "Usage: ae next [--attach]   Name the top running session needing attention.",
        "       ae jump [--attach]   Alias for ae next.",
        "",
        "Read-only by default: prints \"<session>  attn:<reason>  rank:<n>  <agent>[  <question>]\"",
        "and exits 0, or a message on stderr and non-zero when nothing needs attention.",
        "--attach (alias --switch) uses its recorded server: switch-client on that server,",
        "attach-session outside tmux, or an attach command from another tmux server.",
        "",
    ]
    .join("\n");
    assert_eq!(String::from_utf8_lossy(&help.stderr), expected);

    let refused = ae()
        .env_clear()
        .env("AE_HOME", "/nonexistent/ae")
        .args(["next", "--frobnicate"])
        .output()
        .expect("the ae binary should run");
    assert_eq!(refused.status.code(), Some(2), "{:?}", refused.status);
    assert!(refused.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "ae next: unknown argument '--frobnicate' (see: ae next --help)\n"
    );
}

#[test]
fn attach_from_a_foreign_server_prints_the_recorded_destination_command() {
    // Pane ids and session names may repeat across servers. The chosen
    // session is revalidated on its recorded server, while the caller's socket
    // decides that a switch-client would cross servers and must become a hint.
    let fixture = NextFixture::plant("elsewhere");
    let elsewhere = fixture.scratch.join("e");
    let other = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(elsewhere.clone()));
    let mut create = ae::tmux::server_args(&other);
    create
        .extend(["-f", "/dev/null", "new-session", "-d", "-s", "nx-hotel"].map(ToOwned::to_owned));
    assert!(
        run_tmux(&create, &fixture.scratch).0,
        "the second server must come up"
    );

    let hinted = fixture.run(
        &["next", "--attach"],
        &[
            ("TMUX", &format!("{},1,0", elsewhere.display())),
            ("TMUX_PANE", "%0"),
        ],
    );
    let mut kill = ae::tmux::server_args(&other);
    kill.push("kill-server".to_owned());
    let _ = run_tmux(&kill, &fixture.scratch);
    fixture.tear_down();

    assert_eq!(hinted.0, Some(0), "{hinted:?}");
    assert_eq!(
        hinted.1,
        format!(
            "Session 'nx-hot' is on another tmux server. Attach with: tmux -S {} attach -t \"=nx-hot\"\n",
            fixture.socket.display()
        ),
        "the target's recorded server, not the caller's prefix sibling: {hinted:?}"
    );
    assert!(hinted.2.is_empty(), "{hinted:?}");
}

#[test]
fn attach_jumps_on_the_ambient_server_and_tmux_own_status_is_the_command_s() {
    // The jump itself. `TMUX_TMPDIR` points a BARE `tmux` at this fixture's
    // server, and `$TMUX` is absent — so the caller is provably OUTSIDE tmux and
    // the verb is `attach-session`, with no dependence on whether the lane
    // running this test has a controlling terminal.
    let fixture = NextFixture::plant("jump");
    let attached = fixture.run(
        &["next", "--attach"],
        &[("TMUX_TMPDIR", &fixture.scratch.display().to_string())],
    );
    fixture.tear_down();

    assert!(
        attached.1.is_empty(),
        "the jump prints nothing of its own: {attached:?}"
    );
    assert_ne!(
        attached.0,
        Some(0),
        "an unattached server cannot be jumped to: {attached:?}"
    );
    assert!(
        !attached.2.contains("disappeared before attach")
            && !attached.2.contains("no running session needs attention")
            && !attached.2.contains("No confirmed requests"),
        "the selection ran and the session was there; the refusal is tmux's: {attached:?}"
    );
}

#[test]
fn attach_reports_being_already_there_rather_than_jumping_to_it() {
    // Frozen's inside-ness rule has TWO halves, and this pins the second: the
    // tty comparison that separates a real pane from an inherited `$TMUX` is
    // allowed to be UNANSWERABLE, and then `$TMUX` is trusted "as ae always
    // has" — a probe that cannot speak must not become a verdict.
    let fixture = NextFixture::plant("already");
    let bin = fixture.scratch.join("bin");
    std::fs::create_dir_all(&bin).expect("a shim directory");
    std::fs::write(bin.join("ps"), "#!/bin/sh\nexit 1\n").expect("a ps that refuses");
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "a fixture executable"
    )]
    std::fs::set_permissions(
        bin.join("ps"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("the shim is executable");
    crate::warm::script(&bin.join("ps"));
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let already = fixture.run(
        &["next", "--attach"],
        &[
            ("PATH", &path),
            ("TMUX", &fixture.tmux_env()),
            ("TMUX_PANE", &fixture.hot_pane.clone()),
        ],
    );
    fixture.tear_down();

    assert_eq!(already.0, Some(0), "{already:?}");
    assert_eq!(
        already.1, "ae next: already in 'nx-hot' (attn:dead).\n",
        "frozen prints this one on stdout, not stderr: {already:?}"
    );
    assert!(already.2.is_empty(), "{already:?}");
}

const TORNFIX_INCOMPLETE_STATE: &[u8] =
    br#"{"ts":"2026-12-04T00:00:00Z","actor":"worker","action":"state","ref":"working""#;

#[test]
fn tornfix_requests_keeps_the_latest_complete_reply() {
    let fx = Tracked::new("tfqr");
    let id = ask_from_main(&fx, "tornfix question");
    let replied = fx.run(
        ae::cli::REPLY,
        Some(&fx.worker),
        &[&id, "complete answer"],
        &[],
    );
    assert_eq!(
        replied,
        (
            Some(0),
            reply_receipt("lead", &fx.main),
            reply_unknown(&fx, &id)
        )
    );
    let journal = fx.dir.join("events.jsonl");
    let complete = std::fs::read(&journal).expect("the real ask and reply");
    assert!(complete.ends_with(b"\n"));
    let read = || ae::reply::find(&fx.dir, &id).map(|request| request.status);
    assert_eq!(read(), Some(ae::requests::Status::Replied));
    let before = requests_all(&fx);
    assert!(
        before.lines().any(|line| line.contains(&id)
            && line.contains("replied")
            && line.contains("complete answer")),
        "requests must show the complete reply: {before}"
    );
    let mut torn = complete;
    torn.extend_from_slice(TORNFIX_INCOMPLETE_STATE);
    std::fs::write(&journal, torn).expect("snapshot with an unfinished state row");
    // The journal decides each row. The wall clock only supplies AGE.
    let header = before.lines().next().expect("requests table header");
    let without_age = |table: &str| {
        let mut bytes = table.as_bytes().to_vec();
        if let Some(age_start) = header.find(" AGE ").map(|at| at + 1) {
            let age_end = header.find(" FROM ").expect("FROM follows AGE");
            for row in bytes
                .split_mut(|byte| *byte == b'\n')
                .skip(1)
                .take_while(|row| row.first().is_some_and(u8::is_ascii_alphabetic))
            {
                row.get_mut(age_start..age_end)
                    .expect("complete AGE cell")
                    .fill(b' ');
            }
        }
        bytes
    };
    assert_eq!(
        without_age(&requests_all(&fx)),
        without_age(&before),
        "the unfinished row must leave the requests table unchanged"
    );
    assert_eq!(read(), Some(ae::requests::Status::Replied));
}

#[test]
fn tornfix_reply_lookup_still_finds_the_latest_open_request() {
    let fx = Tracked::new("tfqo");
    let id = ask_from_main(&fx, "still open");
    let journal = fx.dir.join("events.jsonl");
    let mut bytes = std::fs::read(&journal).expect("the real ask");
    let read = || ae::reply::find(&fx.dir, &id).map(|request| request.status);
    assert_eq!(read(), Some(ae::requests::Status::Pending));
    assert!(bytes.ends_with(b"\n"));
    bytes.extend_from_slice(TORNFIX_INCOMPLETE_STATE);
    std::fs::write(&journal, bytes).expect("snapshot with an unfinished state row");
    assert_eq!(read(), Some(ae::requests::Status::Pending));
}

#[test]
fn tornfix_state_takes_the_new_declaration_only_after_its_newline() {
    let fx = Tracked::new("tfs");
    let working = fx.run(
        ae::cli::STATE,
        Some(&fx.main),
        &["working", "--until", "20m", "keep this declaration"],
        &[],
    );
    assert_eq!(working.0, Some(0), "{working:?}");
    let read = || fx.run(ae::cli::STATE, Some(&fx.main), &[], &[]);
    let before = read();
    assert_eq!(before.0, Some(0), "{before:?}");
    assert!(
        before
            .1
            .contains("lead state: working — keep this declaration"),
        "{before:?}"
    );
    assert!(before.1.contains("quiet until "), "{before:?}");
    let journal = fx.dir.join("events.jsonl");
    let mut bytes = std::fs::read(&journal).expect("the real state declaration");
    assert!(bytes.ends_with(b"\n"));
    bytes.extend_from_slice(br#"{"ts":"2026-12-04T00:00:00Z","actor":"lead","action":"state","ref":"blocked","summary":"new declaration"}"#);
    std::fs::write(&journal, &bytes).expect("valid JSON without its terminating line feed");
    assert_eq!(
        read(),
        before,
        "the incomplete declaration cannot displace the prior one"
    );
    bytes.push(b'\n');
    std::fs::write(&journal, bytes).expect("the same declaration, now complete");
    let after = read();
    assert_eq!(after.0, Some(0), "{after:?}");
    assert!(
        after.1.contains("lead state: blocked — new declaration"),
        "{after:?}"
    );
    assert!(!after.1.contains("quiet until "), "{after:?}");
}
