//! The ENTRY's environment doors — every ambient fact an invocation carries.
//!
//! Nothing stands in front of the core, so every one of these facts is read
//! HERE, at a named door, with the reason at the site — which is what
//! `clippy.toml`'s `disallowed-methods` deny requires of any world read.
//!
//! | Door | What it decides | Read in |
//! |---|---|---|
//! | `HOME` | where ae state lives, in both shapes | both |
//! | `PWD` | the caller's working directory | both |
//! | `AE_HOME` | relocates ALL ae state | CHECKOUT only |
//! | `CONFIG_FILE` | which global config is read | CHECKOUT only |
//! | `AE_TMUX_SERVER` + `AE_TMUX_SERVER_KIND` | which tmux server a launch lands on | CHECKOUT only |
//! | `AE_NO_AUTOSTART` | start no companion and no orchestrator | both |
//! | `TMUX` | is this shell in a pane, and which server | both |
//! | `TMUX_PANE` | which pane, for `stop` and `watchdog` | both (at its own site) |

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::inventory::ServerId;
use crate::shape::Shape;

/// The isolated tmux server a launch uses when no checkout override was declared.
pub const DEFAULT_SERVER_NAME: &str = "ae";

/// The server ae launches used before ae gained its own named server.
pub const HISTORICAL_SERVER_NAME: &str = "default";

/// `$HOME`, or `None` when it is unset or empty.
#[must_use]
pub fn home() -> Option<PathBuf> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: HOME is where ae state lives — the INSTALLED shape pins $HOME/.ae and the CHECKOUT shape defaults to it"
    )]
    let raw = std::env::var_os("HOME");
    raw.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The caller's working directory, as the caller spells it.
#[must_use]
pub fn cwd() -> PathBuf {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the working directory is a launch's default origin and what a relative config is resolved against"
    )]
    let physical = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: $PWD is the caller's LOGICAL spelling of the launch origin — see the note above"
    )]
    let raw = std::env::var_os("PWD");
    let Some(logical) = raw.map(PathBuf::from).filter(|path| path.is_absolute()) else {
        return physical;
    };
    if same_path(&logical, &physical) {
        logical
    } else {
        physical
    }
}

/// Whether two spellings name the same node once resolved.
pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Where this invocation's state lives — derived by [`crate::instance`].
#[must_use]
pub fn state_root(shape: &Shape) -> Option<PathBuf> {
    let env = crate::instance::Env::read(shape);
    crate::instance::select(shape, &env).map(|selection| selection.root().to_path_buf())
}

/// `AE_HOME` as declared, empty folded to unset.
#[must_use]
pub fn ae_home() -> Option<PathBuf> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: AE_HOME relocates ALL ae state without swapping $HOME — the ae-dev namespace and the bash suites"
    )]
    let raw = std::env::var_os("AE_HOME");
    raw.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The global config this invocation reads — derived by [`crate::instance`].
#[must_use]
pub fn config_file(shape: &Shape, root: &Path) -> PathBuf {
    crate::instance::config_for(shape, &crate::instance::Env::read(shape), root)
}

/// `CONFIG_FILE` as a checkout declares it, empty folded to unset; a published
/// core reads no such variable.
#[must_use]
pub fn declared_config_file(shape: &Shape) -> Option<PathBuf> {
    if !shape.honours_environment() {
        return None;
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: CONFIG_FILE names the global config a checkout run reads — the orchestrator recipe and the bash suites"
    )]
    let raw = std::env::var_os("CONFIG_FILE");
    raw.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The project-local config override at `<cwd>/.ae/config`, when there is one
/// and it is not the `global` config itself: from `$HOME` that path IS the
/// global file, which overrides nothing, however either is spelled.
#[must_use]
pub fn local_config(cwd: &Path, global: Option<&Path>) -> Option<PathBuf> {
    let path = cwd.join(".ae").join("config");
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: a project's own .ae/config overrides the global one, and whether it exists is the whole question"
    )]
    let probe = std::fs::metadata(&path);
    probe
        .is_ok_and(|meta| meta.is_file())
        .then_some(path)
        .filter(|path| !global.is_some_and(|global| same_path(path, global)))
}

/// How a strict directory read treats a path that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrictPresence {
    /// Worker targets and the state root: absence refuses, always.
    Required,
    /// The legacy origin `.ae` dir only: `NotFound` is `Ok(None)`.
    OptionalRoot,
}

/// Why a strict directory read failed. Absence, unreadability and
/// not-a-directory stay distinct so the refusal names the true defect.
/// Only the `OptionalRoot` branch lstats first: there a dangling link is
/// present-invalid, never absence. Required reports dangling as Absent —
/// misnamed, still refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrictDirError {
    /// A required path is not there.
    Absent {
        /// The path as the caller spelled it.
        path: PathBuf,
    },
    /// The path could not be read: permission, I/O, or a node that vanished
    /// between the lstat and the read.
    Unreadable {
        /// The path as the caller spelled it.
        path: PathBuf,
        /// The I/O failure, kept so the refusal can name it.
        kind: std::io::ErrorKind,
    },
    /// The path resolves but is not a directory.
    NotDirectory {
        /// The path as the caller spelled it.
        path: PathBuf,
    },
}

/// Canonicalize `path` and prove the RESOLVED node is a directory —
/// fail-closed: any failure is `Err`, there is no fallback text.
///
/// The record/use contract: RECORD follows one alias and STORES the
/// canonical path; USE re-canonicalizes the STORED path and equality refuses
/// a changed destination. Strict means `Err` with no fallback, not no-follow —
/// a retargeted original alias cannot move a recorded seat, because the alias
/// is never stored. Residual, named: the canonicalize→metadata gap can still
/// swap, so every use re-runs this whole door.
///
/// # Errors
///
/// [`StrictDirError`] on a missing, unreadable, or non-directory path.
pub fn canonical_strict_dir(path: &Path) -> Result<PathBuf, StrictDirError> {
    match strict_dir_core(path, StrictPresence::Required)? {
        Some(canonical) => Ok(canonical),
        // Required never answers `None`; a `None` here fails closed rather
        // than smuggling the caller's spelling back as a proven place.
        None => Err(StrictDirError::Absent {
            path: path.to_path_buf(),
        }),
    }
}

/// The legacy origin `.ae` dir: missing is `Ok(None)` — no protected
/// subtree — while a present root must pass the strict proof.
///
/// # Errors
///
/// [`StrictDirError`] on an unreadable or non-directory present root.
pub fn canonical_optional_ae(path: &Path) -> Result<Option<PathBuf>, StrictDirError> {
    strict_dir_core(path, StrictPresence::OptionalRoot)
}

/// The ONE strict directory classifier: lstat, canonicalize and metadata in
/// one place, under the one allow site, so the review counts exactly three
/// world-read calls, one site, zero `Command`.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: the strict worker-dir classifier — lstat, canonicalize and metadata together prove a recorded target or root is a directory, fail-closed, with a dangling optional origin .ae refusing as present-invalid rather than reading as absent"
)]
fn strict_dir_core(
    path: &Path,
    presence: StrictPresence,
) -> Result<Option<PathBuf>, StrictDirError> {
    if presence == StrictPresence::OptionalRoot {
        // Lstat FIRST, on this branch only: only `NotFound` is absence. A
        // dangling link or an unreadable node is PRESENT-but-invalid and
        // refuses — `canonicalize` maps both to `ENOENT`, so it cannot make
        // this distinction and must never be asked to. (Required skips the
        // lstat: a dangling required path reports `Absent`, which misnames
        // the symptom but refuses all the same.)
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(StrictDirError::Unreadable {
                    path: path.to_path_buf(),
                    kind: error.kind(),
                });
            }
            Ok(_) => {}
        }
    }
    let canonical = match std::fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(error)
            if presence == StrictPresence::Required
                && error.kind() == std::io::ErrorKind::NotFound =>
        {
            return Err(StrictDirError::Absent {
                path: path.to_path_buf(),
            });
        }
        // A present root that vanished after the lstat refuses rather
        // than degrading to absence: it was there a moment ago.
        Err(error) => {
            return Err(StrictDirError::Unreadable {
                path: path.to_path_buf(),
                kind: error.kind(),
            });
        }
    };
    // `Path::is_dir` swallows the error it meets; the metadata result
    // keeps unreadable distinct from not-a-directory.
    match std::fs::metadata(&canonical) {
        Ok(meta) if meta.is_dir() => Ok(Some(canonical)),
        Ok(_) => Err(StrictDirError::NotDirectory {
            path: path.to_path_buf(),
        }),
        Err(error) => Err(StrictDirError::Unreadable {
            path: path.to_path_buf(),
            kind: error.kind(),
        }),
    }
}

/// `CLAUDE_CONFIG_DIR` exactly as the caller has it, empty included.
/// The status feed and fleet read the inherited Claude config home.
#[must_use]
#[allow(
    clippy::disallowed_methods,
    reason = "a door: the statusline feed's Claude account is the config home its own claude ran under"
)]
pub fn claude_config_dir() -> Option<std::ffi::OsString> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
}

#[must_use]
#[allow(
    clippy::disallowed_methods,
    reason = "a door: refuse a nested fleet and identify the pipe handoff"
)]
pub(crate) fn fleet_marker() -> Option<std::ffi::OsString> {
    std::env::var_os("AE_FLEET")
}

#[must_use]
#[allow(
    clippy::disallowed_methods,
    reason = "a door: distinguish inherited Codex accounts before a fleet launch"
)]
pub(crate) fn codex_home() -> Option<std::ffi::OsString> {
    std::env::var_os("CODEX_HOME")
}

/// `AE_NO_AUTOSTART=1`: start no companion: neither the watchdog nor the
/// Telegram bridge, and no Teams bridge autostart or watchdog revive.
#[must_use]
pub fn no_autostart() -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the operator's AE_NO_AUTOSTART=1 suppresses the watchdog and telegram companions"
    )]
    let raw = std::env::var_os("AE_NO_AUTOSTART");
    raw.is_some_and(|value| value == "1")
}

/// `AE_VERSION` — the target pin, and the ONE word that reads it is
/// [`crate::upgrade`].
#[must_use]
pub fn target_version() -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: AE_VERSION is `ae upgrade`'s target pin and nothing else's input"
    )]
    let raw = std::env::var_os("AE_VERSION");
    raw.filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

/// The host's BOOT TIME as epoch seconds, or `None` when it cannot be read.
///
/// The one fact that separates the two ways a tmux socket goes missing. A
/// reboot takes every socket under `/tmp/tmux-<uid>/` with it, and no process
/// survives it — so a session whose own live facts all predate this moment
/// cannot be held by anything still running. [`crate::tmux::classify_absence`]
/// is the only reader, and it fails closed on the `None`.
///
/// Two spellings, because the two platforms expose it two ways and ae has no
/// libc to ask: Linux publishes `btime` in `/proc/stat`, macOS answers
/// `sysctl -n kern.boottime`. Which one is tried is decided by what EXISTS, not
/// by a compile-time `cfg` — the file read is free where there is no file.
///
/// `AE_TEST_BOOT_TIME` overrides both, and only in the CHECKOUT shape: the
/// hermetic suite has to place a boot on either side of a fixture's own
/// activity, and a real reboot is not a thing a test can arrange.
///
/// A value the host PROVED is read once per process and reused: it cannot change
/// while the process lives, and a long-lived `ae app` asks on every refresh. A
/// failed read is never remembered, so the next call asks again; the override is
/// read on every call and never enters the memo.
#[must_use]
pub fn boot_time(shape: &Shape) -> Option<i64> {
    let declared = if shape.honours_environment() {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: AE_TEST_BOOT_TIME places the host's boot on either side of a fixture's recorded activity — the hermetic suite, CHECKOUT only"
        )]
        let raw = std::env::var_os("AE_TEST_BOOT_TIME");
        raw.filter(|value| !value.is_empty())
    } else {
        None
    };
    resolve_boot(declared, &PROVEN_BOOT, read_host_boot)
}

/// The extra directory the dictation's managed-settings gate checks beside
/// the host's own (`dictate::managed_root`): `AE_TEST_CLAUDE_MANAGED_DIR`,
/// and only in the CHECKOUT shape, so the hermetic suite can plant a managed
/// file where a test may write. It adds a directory and never replaces the
/// host's: the gate refuses when either holds a managed node.
#[must_use]
pub fn claude_managed_test_root(shape: &Shape) -> Option<PathBuf> {
    claude_managed_test_root_with(shape, || {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: AE_TEST_CLAUDE_MANAGED_DIR adds a fixture's scratch directory to the dictation's managed-settings gate — the hermetic suite, CHECKOUT only"
        )]
        let raw = std::env::var_os("AE_TEST_CLAUDE_MANAGED_DIR");
        raw
    })
}

/// [`claude_managed_test_root`] with its one variable read by `lookup`, which
/// only the CHECKOUT shape calls. An empty value is no directory.
#[must_use]
pub fn claude_managed_test_root_with(
    shape: &Shape,
    lookup: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    if !shape.honours_environment() {
        return None;
    }
    lookup()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// What the host proved about its boot, kept for the life of the process.
static PROVEN_BOOT: OnceLock<i64> = OnceLock::new();

/// A declared override answers alone and touches nothing; otherwise the proven
/// value, else one host read whose `Some` is kept and whose `None` is not.
fn resolve_boot(
    declared: Option<OsString>,
    proven: &OnceLock<i64>,
    host: impl FnOnce() -> Option<i64>,
) -> Option<i64> {
    if let Some(declared) = declared {
        return declared.to_string_lossy().trim().parse().ok();
    }
    if let Some(boot) = proven.get() {
        return Some(*boot);
    }
    let boot = host()?;
    let _ = proven.set(boot);
    Some(boot)
}

/// One read of the host's boot time: `/proc/stat` where it exists, else sysctl.
fn read_host_boot() -> Option<i64> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: /proc/stat is where Linux publishes the host's boot time, and its absence is how this reader knows it is not on Linux"
    )]
    let proc_stat = std::fs::read_to_string("/proc/stat");
    if let Ok(text) = proc_stat {
        return parse_proc_stat_btime(&text);
    }
    let (succeeded, stdout) = crate::transport::run_sysctl();
    succeeded.then(|| parse_kern_boottime(&stdout)).flatten()
}

/// Linux: the `btime <epoch>` record of `/proc/stat`.
fn parse_proc_stat_btime(text: &str) -> Option<i64> {
    text.lines()
        .find_map(|line| line.trim_end().strip_prefix("btime "))
        .and_then(|value| value.trim().parse().ok())
}

/// macOS: the `sec` field of `sysctl -n kern.boottime`, which answers
/// `{ sec = 1789105855, usec = 0 } Thu Sep 11 07:50:55 2026` — measured on
/// Darwin 25.6.
fn parse_kern_boottime(text: &str) -> Option<i64> {
    let after = text.split("sec = ").nth(1)?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `$TMUX_TMPDIR`, or `None` when unset or empty.
#[must_use]
pub fn tmux_tmpdir_env() -> Option<OsString> {
    #[allow(clippy::disallowed_methods, reason = "a door: socket dir")]
    let raw = std::env::var_os("TMUX_TMPDIR");
    raw.filter(|value| !value.is_empty())
}

/// `$TMUX`, or `None` when unset or empty.
#[must_use]
pub fn tmux_env() -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: $TMUX is tmux's own marker — the socket path, the client pid and the session id, comma-separated"
    )]
    let raw = std::env::var_os("TMUX");
    raw.filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

/// `$AE_SESSION`, or `None` when unset or empty.
///
/// Read ONLY as a refusal marker: the recorded-pair `--solo` drop refuses a
/// caller that carries an ae-session marker without a complete readable
/// `TMUX` + `TMUX_PANE` pair. It never identifies a session or a caller and
/// never grants anything.
#[must_use]
pub fn ae_session_env() -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: $AE_SESSION is the ownership marker a pane of an ae session inherits; it is read only as a refusal marker by the recorded-pair --solo drop gate, never to identify a caller"
    )]
    let raw = std::env::var_os("AE_SESSION");
    raw.filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

/// How the caller's `TMUX` marker reads, with ABSENT and MALFORMED kept apart:
/// the identity observation must never treat an unusable marker as no marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallerServer {
    /// `TMUX` is unset or empty.
    Absent,
    /// `TMUX` is set but names no absolute socket (relative or malformed).
    Malformed,
    /// `TMUX` names an absolute socket.
    Resolved(ServerId),
}

/// The caller-server READING, for callers that must tell absent from malformed.
#[must_use]
pub fn caller_server_reading() -> CallerServer {
    match tmux_env() {
        None => CallerServer::Absent,
        Some(marker) => caller_server_from_marker(Some(&marker))
            .map_or(CallerServer::Malformed, CallerServer::Resolved),
    }
}

/// The server whose client invoked ae, resolved only from tmux's own marker.
///
/// A checkout's `AE_TMUX_SERVER*` pair redirects launches; it says nothing
/// about where `$TMUX_PANE` lives. A malformed or relative marker names no
/// caller server rather than falling through to an ambient guess.
#[must_use]
pub fn caller_server() -> Option<ServerId> {
    match caller_server_reading() {
        CallerServer::Resolved(server) => Some(server),
        CallerServer::Absent | CallerServer::Malformed => None,
    }
}

fn caller_server_from_marker(marker: Option<&str>) -> Option<ServerId> {
    let socket = marker?.split(',').next()?;
    let path = Path::new(socket);
    path.is_absolute()
        .then(|| ServerId::Selected(crate::meta::Selector::Socket(path.to_owned())))
}

/// The explicit server on which launches predating the isolated `ae` server
/// were created. `-L default` honours tmux's ordinary `$TMUX_TMPDIR` lookup
/// without ever consulting the caller's `$TMUX` marker.
#[must_use]
pub fn historical_server() -> ServerId {
    ServerId::Selected(crate::meta::Selector::Name(
        HISTORICAL_SERVER_NAME.to_owned(),
    ))
}

/// `$TMUX_PANE` — the pane THIS process sits in, or `None`.
#[must_use]
pub fn calling_pane_id() -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the pane ae was invoked from is TMUX_PANE, which tmux sets in every pane's environment"
    )]
    let raw = std::env::var_os("TMUX_PANE");
    raw.filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

/// The `AE_TMUX_SERVER` / `AE_TMUX_SERVER_KIND` pair exactly as declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The kind, VERBATIM when it was set — including `ambiguous`, including
    /// the empty string, and including a word nothing here has heard of.
    pub kind: String,
    /// The value, empty when the variable was unset.
    pub value: String,
}

/// The declared server pair, or `None` when NEITHER variable is set.
#[must_use]
pub fn declared_server(shape: &Shape) -> Option<Declared> {
    if !shape.honours_environment() {
        return None;
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the AE_TMUX_SERVER pair names which tmux server a launch lands on — the ae-dev namespace and the bash suites"
    )]
    let (value, kind) = (
        std::env::var_os("AE_TMUX_SERVER"),
        std::env::var_os("AE_TMUX_SERVER_KIND"),
    );
    if value.is_none() && kind.is_none() {
        return None;
    }
    let value = value.map(|raw| raw.to_string_lossy().into_owned());
    let kind = match kind {
        Some(raw) => raw.to_string_lossy().into_owned(),
        None if value.as_deref().is_some_and(|v| v.starts_with('/')) => "socket".to_owned(),
        None => "name".to_owned(),
    };
    Some(Declared {
        kind,
        value: value.unwrap_or_default(),
    })
}

/// Which server the two PROBES may ask, as a value.
#[must_use]
pub fn probe_target(declared: Option<&Declared>) -> Option<ServerId> {
    let Some(declared) = declared else {
        return Some(ServerId::Ambient);
    };
    if declared.kind == "ambiguous" {
        return None;
    }
    ServerId::from_typed_flags(&declared.kind, &declared.value).ok()
}

/// The server a launch targets: the declared checkout override, or ae's own
/// named server. The caller's ambient server is never a launch destination.
#[must_use]
pub fn launch_target(declared: Option<&Declared>) -> Option<ServerId> {
    let Some(declared) = declared else {
        return Some(crate::instance::own_server());
    };
    if declared.kind == "ambiguous" {
        return None;
    }
    ServerId::from_typed_flags(&declared.kind, &declared.value).ok()
}

/// Where a launch ACTUALLY lands, as the typed pair `(kind, value)`.
///
/// A running named server is upgraded to its proven socket spelling. A cold
/// named server keeps its name so `new-session` creates exactly that server.
#[must_use]
pub fn resolve_launch_server(declared: Option<&Declared>) -> (String, String) {
    if let Some(server) = launch_target(declared)
        && let Some(socket) = crate::transport::observe_socket_path(&server)
    {
        return prove_socket(&server, socket);
    }
    if let Some(declared) = declared {
        return (declared.kind.clone(), declared.value.clone());
    }
    ("name".to_owned(), crate::instance::own_server_name())
}

/// Turn a server's own `#{socket_path}` answer into the recorded pair.
fn prove_socket(server: &ServerId, socket: String) -> (String, String) {
    if Path::new(&socket).is_absolute() {
        return ("socket".to_owned(), socket);
    }
    let candidate = std::fs::canonicalize(&socket).ok();
    if let Some(pid) = crate::transport::observe_server_pid(server)
        && let Some(candidate) = candidate
        && let Some(text) = candidate.to_str()
        && crate::transport::observe_server_pid(&ServerId::Selected(crate::meta::Selector::Socket(
            candidate.clone(),
        ))) == Some(pid)
    {
        return ("socket".to_owned(), text.to_owned());
    }
    ("ambiguous".to_owned(), socket)
}

/// Whether this invocation is really inside a tmux pane — frozen's
/// `_ae_inside_tmux`, and NOT a bare `$TMUX` test.
///
/// # Errors
///
/// Propagates a write failure on the caller's stream.
pub fn inside_tmux(
    server: Option<&ServerId>,
    err: &mut impl std::io::Write,
) -> crate::error::Result<bool> {
    if tmux_env().is_none() {
        return Ok(false);
    }
    let Some(server) = server else {
        return Ok(true);
    };
    let (Some(tty), Some(panes)) = (
        crate::procs::own_tty(),
        crate::transport::observe_pane_ttys(server),
    ) else {
        return Ok(true);
    };
    if panes.is_empty() || crate::tmux::tty_is_a_pane(&tty, &panes) {
        return Ok(true);
    }
    writeln!(
        err,
        "ae: stale $TMUX inherited (this shell is not a tmux pane) — attaching normally."
    )?;
    Ok(false)
}

/// The inherited variables an INSTALLED ae ignores, `NAME=value` each, in a
/// fixed order — one aggregated notice.
#[must_use]
pub fn ignored(shape: &Shape) -> Vec<String> {
    let Some(home) = shape.published_home() else {
        return Vec::new();
    };
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the aggregated notice must name what was SET, so it reads the four variables an installed run then ignores"
    )]
    let read = |name: &str| std::env::var_os(name);
    let mut out = Vec::new();
    let mut note = |name: &str, value: &std::ffi::OsStr| {
        out.push(format!("{name}={}", value.to_string_lossy()));
    };
    if let Some(value) = read("AE_HOME").filter(|value| !same_place(Path::new(value), home)) {
        note("AE_HOME", &value);
    }
    if let Some(value) =
        read("CONFIG_FILE").filter(|value| !same_place(Path::new(value), &home.join("config")))
    {
        note("CONFIG_FILE", &value);
    }
    for name in ["AE_TMUX_SERVER", "AE_TMUX_SERVER_KIND"] {
        if let Some(value) = read(name) {
            note(name, &value);
        }
    }
    out
}

/// Whether two paths name the same PLACE, not merely the same text.
fn same_place(left: &Path, right: &Path) -> bool {
    left == right || resolved_place(left) == resolved_place(right)
}

/// `path` with every link on the way to it resolved.
fn resolved_place(path: &Path) -> PathBuf {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: an aggregated notice about paths has to compare places, not spellings"
    )]
    let whole = std::fs::canonicalize(path);
    if let Ok(whole) = whole {
        return whole;
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_path_buf();
    };
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the same comparison, one directory up, for a file that does not exist yet"
    )]
    let holder = std::fs::canonicalize(parent);
    holder.map_or_else(|_| path.to_path_buf(), |holder| holder.join(name))
}

/// The one line [`ignored`] is reported with, or `None` when there is nothing
/// to report.
#[must_use]
pub fn notice(ignored: &[String]) -> Option<String> {
    (!ignored.is_empty()).then(|| {
        format!(
            "ae: ignoring inherited {}",
            crate::terminal::inert(&ignored.join(" "))
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Selector;

    fn installed() -> Shape {
        Shape::Installed {
            home: PathBuf::from("/u/me/.ae"),
            version_dir: PathBuf::from("/u/me/.ae/versions/1.2.3"),
            version: "1.2.3".to_owned(),
        }
    }

    #[test]
    fn an_installed_run_reads_no_server_pair_at_all() {
        assert_eq!(declared_server(&installed()), None);
        assert_eq!(state_root(&installed()), Some(PathBuf::from("/u/me/.ae")));
        assert_eq!(
            config_file(&installed(), Path::new("/u/me/.ae")),
            PathBuf::from("/u/me/.ae/config")
        );
    }

    #[test]
    fn the_probe_target_is_the_shim_the_wrapper_installed() {
        assert_eq!(probe_target(None), Some(ServerId::Ambient));
        assert_eq!(
            probe_target(Some(&Declared {
                kind: "socket".to_owned(),
                value: "/tmp/s.sock".to_owned(),
            })),
            Some(ServerId::Selected(Selector::Socket(PathBuf::from(
                "/tmp/s.sock"
            ))))
        );
        assert_eq!(
            probe_target(Some(&Declared {
                kind: "name".to_owned(),
                value: "ae-dev".to_owned(),
            })),
            Some(ServerId::Selected(Selector::Name("ae-dev".to_owned())))
        );
        // The refusing shim: never the ambient server.
        for declared in [
            Declared {
                kind: "ambiguous".to_owned(),
                value: "relative.sock".to_owned(),
            },
            Declared {
                kind: "ambiguous".to_owned(),
                value: String::new(),
            },
            Declared {
                kind: "name".to_owned(),
                value: String::new(),
            },
            Declared {
                kind: String::new(),
                value: "/tmp/s.sock".to_owned(),
            },
            Declared {
                kind: "socket-ish".to_owned(),
                value: "/tmp/s.sock".to_owned(),
            },
        ] {
            assert_eq!(probe_target(Some(&declared)), None, "{declared:?}");
        }
    }

    #[test]
    fn a_launch_defaults_to_aes_named_server_and_never_to_ambient() {
        assert_eq!(
            launch_target(None),
            Some(ServerId::Selected(Selector::Name(
                DEFAULT_SERVER_NAME.to_owned()
            )))
        );
        assert_ne!(launch_target(None), Some(ServerId::Ambient));
    }

    #[test]
    fn the_caller_server_comes_only_from_tmuxs_absolute_socket_field() {
        assert_eq!(caller_server_from_marker(None), None);
        assert_eq!(caller_server_from_marker(Some("relative,123,4")), None);
        assert_eq!(caller_server_from_marker(Some(",123,4")), None);
        assert_eq!(
            caller_server_from_marker(Some("/tmp/tmux-501/default,123,4")),
            Some(ServerId::Selected(Selector::Socket(PathBuf::from(
                "/tmp/tmux-501/default"
            ))))
        );
    }

    #[test]
    fn the_historical_server_is_explicitly_named_and_never_ambient() {
        assert_eq!(
            historical_server(),
            ServerId::Selected(Selector::Name(HISTORICAL_SERVER_NAME.to_owned()))
        );
        assert_ne!(historical_server(), ServerId::Ambient);
    }

    #[test]
    fn a_declared_launch_target_wins_and_an_ambiguous_pair_refuses() {
        assert_eq!(
            launch_target(Some(&Declared {
                kind: "socket".to_owned(),
                value: "/tmp/declared.sock".to_owned(),
            })),
            Some(ServerId::Selected(Selector::Socket(PathBuf::from(
                "/tmp/declared.sock"
            ))))
        );
        assert_eq!(
            launch_target(Some(&Declared {
                kind: "ambiguous".to_owned(),
                value: "relative.sock".to_owned(),
            })),
            None
        );
    }

    #[test]
    fn an_unroutable_declared_pair_still_crosses_verbatim() {
        // The probe refuses, so nothing is asked and the pair is handed on as
        // it stands — the core, not this module, issues the refusal.
        let declared = Declared {
            kind: "ambiguous".to_owned(),
            value: "relative.sock".to_owned(),
        };
        assert_eq!(
            resolve_launch_server(Some(&declared)),
            ("ambiguous".to_owned(), "relative.sock".to_owned())
        );
    }

    #[test]
    fn an_absolute_socket_answer_is_the_pair() {
        assert_eq!(
            prove_socket(&ServerId::Ambient, "/tmp/tmux-501/ae".to_owned()),
            ("socket".to_owned(), "/tmp/tmux-501/ae".to_owned())
        );
    }

    #[test]
    fn each_platform_spelling_of_the_boot_time_reads_the_same_epoch() {
        // Linux, with the record it actually sits among.
        assert_eq!(
            parse_proc_stat_btime("cpu  1 2 3\nintr 9\nctxt 55\nbtime 1789105855\nprocesses 400\n"),
            Some(1_789_105_855)
        );
        // macOS, whose answer carries a SECOND `sec = ` in `usec`.
        assert_eq!(
            parse_kern_boottime("{ sec = 1789105855, usec = 214461 } Thu Sep 11 07:50:55 2026\n"),
            Some(1_789_105_855)
        );
        // Neither reader guesses: a shape it does not know is no boot time,
        // which `classify_absence` then fails closed on.
        for absent in ["", "cpu 1 2 3\n", "btime\n", "btime nonsense\n"] {
            assert_eq!(parse_proc_stat_btime(absent), None, "{absent:?}");
        }
        for absent in ["", "{ }\n", "{ sec = , usec = 0 }\n", "sec = -1\n"] {
            assert_eq!(parse_kern_boottime(absent), None, "{absent:?}");
        }
    }

    #[test]
    fn this_host_can_answer_when_it_booted() {
        // Non-vacuity for the door itself: the two spellings above are pure
        // text, and a parser that never meets the real output proves nothing.
        let boot = boot_time(&Shape::Checkout);
        let now = crate::time::Timestamp::now().epoch();
        let boot = boot.unwrap_or_else(|| panic!("this host must be able to name its boot time"));
        assert!(
            boot > 1_577_836_800 && boot <= now,
            "boot {boot} is not a plausible past instant (now {now})"
        );
    }

    #[test]
    fn the_notice_names_only_what_would_have_changed_behaviour() {
        assert_eq!(ignored(&Shape::Checkout), Vec::<String>::new());
        assert_eq!(notice(&[]), None);
        assert_eq!(
            notice(&["AE_HOME=/x".to_owned(), "AE_TMUX_SERVER=".to_owned()]),
            Some("ae: ignoring inherited AE_HOME=/x AE_TMUX_SERVER=".to_owned())
        );
    }

    /// A scratch root, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-doors-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_strict_door_proves_a_directory_and_names_the_defect() {
        let scratch = Scratch::new("strict");
        let target = scratch.0.join("target");
        std::fs::create_dir(&target).unwrap();
        let canonical = canonical_strict_dir(&target).unwrap();
        assert!(canonical.is_absolute());
        // A file is not a directory, however it is spelled.
        let file = scratch.0.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(
            canonical_strict_dir(&file),
            Err(StrictDirError::NotDirectory { .. })
        ));
        // A symlink to a file resolves to a file and refuses the same way.
        std::os::unix::fs::symlink(&file, scratch.0.join("link-to-file")).unwrap();
        assert!(matches!(
            canonical_strict_dir(&scratch.0.join("link-to-file")),
            Err(StrictDirError::NotDirectory { .. })
        ));
        // A symlink to a directory proves the DESTINATION, not the spelling.
        std::os::unix::fs::symlink(&target, scratch.0.join("link-to-dir")).unwrap();
        assert_eq!(
            canonical_strict_dir(&scratch.0.join("link-to-dir")).unwrap(),
            canonical
        );
        // Absence is its own error, never a fallback and never silence.
        assert!(matches!(
            canonical_strict_dir(&scratch.0.join("missing")),
            Err(StrictDirError::Absent { .. })
        ));
    }

    #[test]
    fn the_optional_root_reads_only_not_found_as_absence() {
        let scratch = Scratch::new("optional");
        // Missing: no protected subtree.
        assert_eq!(canonical_optional_ae(&scratch.0.join("nope")), Ok(None));
        // Present: strictly proven.
        let ae = scratch.0.join(".ae");
        std::fs::create_dir(&ae).unwrap();
        assert!(canonical_optional_ae(&ae).unwrap().is_some());
        // Dangling: present-but-invalid, never absence.
        std::os::unix::fs::symlink(scratch.0.join("gone"), scratch.0.join("dangling")).unwrap();
        assert!(matches!(
            canonical_optional_ae(&scratch.0.join("dangling")),
            Err(StrictDirError::Unreadable { .. })
        ));
        // Present-but-a-file: strictly refused.
        let file = scratch.0.join("file-ae");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(
            canonical_optional_ae(&file),
            Err(StrictDirError::NotDirectory { .. })
        ));
    }

    #[test]
    fn the_strict_door_refuses_what_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new("unreadable");
        let locked = scratch.0.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Premise, three ways: PermissionDenied exercises the pin; a
        // root/capability process sees NotFound instead and skips; ANY other
        // outcome fails loudly rather than silently testing nothing.
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: this test's own premise check — that `locked` really is unreadable for this process — see clippy.toml"
        )]
        let probe = std::fs::metadata(locked.join("x"));
        let restore = || std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
        match probe {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                restore().unwrap();
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                restore().unwrap();
                return;
            }
            Err(error) => panic!("unreadable-premise probe failed unexpectedly: {error:?}"),
            Ok(_) => {
                restore().unwrap();
                return;
            }
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let outcome = canonical_strict_dir(&locked.join("child"));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(outcome, Err(StrictDirError::Unreadable { .. })));
    }

    #[test]
    fn a_proven_boot_is_read_from_the_host_once_and_reused() {
        let slot = OnceLock::new();
        let reads = &std::cell::Cell::new(0);
        let host = |boot| {
            move || {
                reads.set(reads.get() + 1);
                Some(boot)
            }
        };
        assert_eq!(resolve_boot(None, &slot, host(1_000)), Some(1_000));
        assert_eq!(resolve_boot(None, &slot, host(2_000)), Some(1_000));
        assert_eq!(resolve_boot(None, &slot, host(3_000)), Some(1_000));
        assert_eq!(reads.get(), 1, "later calls must not reach the host again");
    }

    #[test]
    fn a_failed_boot_read_is_not_remembered_and_the_next_call_asks_again() {
        let slot = OnceLock::new();
        assert_eq!(resolve_boot(None, &slot, || None), None);
        assert_eq!(slot.get(), None, "a None must never be stored");
        assert_eq!(resolve_boot(None, &slot, || None), None);
        assert_eq!(resolve_boot(None, &slot, || Some(42)), Some(42));
        assert_eq!(slot.get(), Some(&42));
    }

    #[test]
    fn a_declared_boot_is_read_per_call_and_never_enters_or_shadows_the_memo() {
        let no_host = || -> Option<i64> { panic!("a declared boot must not ask the host") };
        let slot = OnceLock::new();
        assert_eq!(resolve_boot(Some("7".into()), &slot, no_host), Some(7));
        assert_eq!(resolve_boot(Some(" 9 ".into()), &slot, no_host), Some(9));
        assert_eq!(slot.get(), None, "an override must not be stored");
        assert_eq!(
            resolve_boot(Some("not a number".into()), &slot, no_host),
            None,
            "an unusable override answers None and does not fall through to the host"
        );
        assert_eq!(resolve_boot(None, &slot, || Some(100)), Some(100));
        assert_eq!(
            resolve_boot(Some("7".into()), &slot, no_host),
            Some(7),
            "a proven host value must not shadow a later override"
        );
        assert_eq!(resolve_boot(None, &slot, no_host), Some(100));
    }

    /// #266: `<cwd>/.ae/config` is no override when it is the global config
    /// itself, however either is spelled; a distinct file stays one.
    #[test]
    fn the_global_config_is_not_its_own_local_override() {
        let scratch = Scratch::new("local-config");
        let home = scratch.0.join("home");
        let global = home.join(".ae/config");
        std::fs::create_dir_all(global.parent().unwrap()).unwrap();
        std::fs::create_dir_all(home.join("sub")).unwrap();
        std::fs::write(&global, "").unwrap();
        let link = scratch.0.join("global-link");
        std::os::unix::fs::symlink(&global, &link).unwrap();
        let home_link = scratch.0.join("home-link");
        std::os::unix::fs::symlink(&home, &home_link).unwrap();
        let dotted = home.join("sub/../.ae/config");
        for (case, cwd, global) in [
            ("equal", &home, &global),
            ("symlinked global", &home, &link),
            ("dotted global", &home, &dotted),
            ("symlinked cwd", &home_link, &global),
        ] {
            assert_eq!(local_config(cwd, Some(global)), None, "{case}");
        }
        let project = scratch.0.join("home/project");
        std::fs::create_dir_all(project.join(".ae")).unwrap();
        std::fs::write(project.join(".ae/config"), "").unwrap();
        let want = Some(project.join(".ae/config"));
        assert_eq!(local_config(&project, Some(&global)), want);
        assert_eq!(
            local_config(&project, None),
            want,
            "no global, nothing to excuse"
        );
        assert_eq!(local_config(&home, None), Some(global.clone()));
    }
}
