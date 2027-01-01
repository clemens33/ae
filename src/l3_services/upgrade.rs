//! `ae upgrade` — fetch the release bundle for this platform and publish it.
//!
//! The one command that must work on a BROKEN install, because it is the thing
//! that repairs one. It runs AHEAD of the version-directory gate
//! ([`crate::shape::validate`]) and reads none of ae's state: everything it
//! needs is its platform, one environment variable, and the network.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The refusal a nonempty argv gets, before anything is fetched.
pub const USAGE: &str = "Usage: AE_VERSION=<calver> ae upgrade";

/// The second line of that refusal: the only supported input is the pin.
pub const USAGE_DETAIL: &str = "ae: upgrade takes no arguments; pin the target with AE_VERSION.";

/// Where release bundles come from.
pub const REPOSITORY: &str = "https://github.com/clemens33/ae";

/// The release manifest naming every tarball of a release.
pub const MANIFEST: &str = "SHA256SUMS";

/// Caps and timeouts.
const TIMEOUT_CONNECT: Duration = Duration::from_secs(15);
const TIMEOUT_RECV_RESPONSE: Duration = Duration::from_mins(1);
const TIMEOUT_GLOBAL: Duration = Duration::from_mins(5);
/// A frequent background check must never inherit the archive download's
/// five-minute budget merely to discover that nothing changed. The budget has
/// two bounds: a slow network, where this one request takes several seconds,
/// and a manual upgrade, which waits `MANUAL_LOCK_WAIT` for the lock that the
/// check holds, so the check must end well before that.
pub const TIMEOUT_LATEST_MANIFEST: Duration = Duration::from_secs(20);
const MAX_MANIFEST_BYTES: u64 = 1 << 20;
const MAX_ARCHIVE_BYTES: u64 = 64 << 20;

/// The newest release whose publish sweeps the DEFAULT root alone. Installing
/// it, or anything older, beside named instances would leave them on a core it
/// then prunes — so a pin at or below it refuses while `<home>/instances` may
/// exist. Set at landing to the version the instance-aware publish rebases on.
const INSTANCE_UNAWARE_LAST: &str = "2026.10.59";

/// The two platforms ae publishes for.
///
/// # Errors
///
/// A platform ae publishes no bundle for.
pub fn platform(os: &str, arch: &str) -> Result<&'static str, String> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("darwin-arm64"),
        ("linux", "x86_64") => Ok("linux-x86_64-musl"),
        ("macos", _) => Err("Intel macOS is unsupported; use an Apple Silicon Mac.".to_owned()),
        ("linux", _) => Err("Linux ARM is unsupported; use a Linux x86_64 machine.".to_owned()),
        _ => Err(format!(
            "unsupported platform: {os}/{arch} (only darwin-arm64 and linux-x86_64 are supported)"
        )),
    }
}

/// This machine's platform.
fn current_platform() -> Result<&'static str, String> {
    platform(std::env::consts::OS, std::env::consts::ARCH)
}

/// What `AE_VERSION` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pin {
    /// Unset: whatever the newest release publishes for this platform.
    Latest,
    /// An exact `CalVer`, with a leading `v` accepted and stripped.
    Exact(String),
}

impl Pin {
    /// Read `AE_VERSION`.
    ///
    /// # Errors
    ///
    /// A value that is not a `CalVer` tag.
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::Latest);
        };
        let version = raw.strip_prefix('v').unwrap_or(raw);
        if !crate::install::is_version(version) {
            return Err(format!(
                "AE_VERSION must be a CalVer tag such as 2026.9.1 (a leading v is accepted): {raw}"
            ));
        }
        Ok(Self::Exact(version.to_owned()))
    }

    /// The release the download URLs are built from.
    #[must_use]
    pub fn release_ref(&self) -> String {
        match self {
            Self::Latest => "latest".to_owned(),
            Self::Exact(version) => format!("v{version}"),
        }
    }
}

/// GitHub's moving latest route or immutable tagged release route.
#[must_use]
pub fn asset_url(release_ref: &str, asset: &str) -> String {
    if release_ref == "latest" {
        format!("{REPOSITORY}/releases/latest/download/{asset}")
    } else {
        format!("{REPOSITORY}/releases/download/{release_ref}/{asset}")
    }
}

/// The bundle name for one version and platform.
#[must_use]
pub fn archive_name(version: &str, platform: &str) -> String {
    format!("ae-{version}-{platform}.tar.gz")
}

/// The version the newest release publishes for `platform`, read out of the
/// release manifest.
///
/// # Errors
///
/// No line names a bundle for `platform`.
pub fn latest_version(manifest: &str, platform: &str) -> Result<String, String> {
    let prefix = "ae-";
    let suffix = format!("-{platform}.tar.gz");
    for line in manifest.lines() {
        let Some((_, name)) = line.split_once("  ") else {
            continue;
        };
        let name = name.strip_prefix('*').unwrap_or(name);
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let Some(version) = rest.strip_suffix(&suffix) else {
            continue;
        };
        if crate::install::is_version(version) {
            return Ok(version.to_owned());
        }
    }
    Err(format!("the latest release has no {platform} bundle"))
}

/// The digest the release manifest records for `asset`.
///
/// # Errors
///
/// No entry, or one that is not 64 lowercase hex digits.
pub fn expected_digest(manifest: &str, asset: &str) -> Result<String, String> {
    for line in manifest.lines() {
        let Some((digest, name)) = line.split_once("  ") else {
            continue;
        };
        if name.strip_prefix('*').unwrap_or(name) != asset {
            continue;
        }
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            break;
        }
        return Ok(digest.to_ascii_lowercase());
    }
    Err(format!(
        "checksum entry for {asset} is missing or malformed"
    ))
}

/// The entries a bundle tarball may carry, and nothing else.
///
/// # Errors
///
/// The first entry that is not one of the four.
pub fn entries_ok(listing: &str, root: &str) -> Result<(), String> {
    for entry in listing.lines().filter(|line| !line.is_empty()) {
        let allowed = [
            root.to_owned(),
            format!("{root}/"),
            format!("{root}/{}", crate::shape::CORE),
            format!("{root}/{}", crate::shape::INSTALLER),
            format!("{root}/{}", crate::shape::MANIFEST),
        ];
        if !allowed.iter().any(|name| name == entry) {
            return Err(format!("archive contains an unexpected path: {entry}"));
        }
    }
    Ok(())
}

/// A release identified by one verified manifest entry, before its archive is
/// downloaded. The archive route is immutable even when discovery used the
/// moving `latest` route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    version: String,
    platform: String,
    archive: String,
    expected_digest: String,
    archive_url: String,
}

impl Candidate {
    #[must_use]
    pub(crate) fn version(&self) -> &str {
        &self.version
    }
}

/// A digest-verified and extracted release kept alive by its private scratch
/// directory until the downloaded core finishes publication.
pub(crate) struct PreparedRelease {
    candidate: Candidate,
    root: PathBuf,
    _scratch: Scratch,
}

impl PreparedRelease {
    #[must_use]
    pub(crate) fn version(&self) -> &str {
        self.candidate.version()
    }
}

/// What the downloaded core answered in automatic mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AutomaticInstall {
    Published(crate::install::Published),
    Superseded { candidate: String, current: String },
}

// ─── the locked client ───────────────────────────────────────────────────

/// The SECOND `ureq::Agent` construction site in this crate, and the difference
/// from [`crate::telegram`]'s is one setting.
fn agent(global: Duration) -> ureq::Agent {
    let crypto = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crypto)
        .build();
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(3)
        .timeout_connect(Some(TIMEOUT_CONNECT))
        .timeout_recv_response(Some(TIMEOUT_RECV_RESPONSE))
        .timeout_global(Some(global))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

fn fetch_network(url: &str, cap: u64, timeout: Duration) -> Result<Vec<u8>, String> {
    fetch(&agent(timeout), url, cap)
}

/// GET `url`, refusing a body larger than `cap`. A failure names the address
/// asked for and then its [`failure_cause`].
fn fetch(agent: &ureq::Agent, url: &str, cap: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut response = agent
        .get(url)
        .call()
        .map_err(|why| format!("could not fetch {url}: {}", failure_cause(&why)))?;
    let mut body = Vec::new();
    let read = response
        .body_mut()
        .as_reader()
        .take(cap + 1)
        .read_to_end(&mut body)
        .map_err(|why| {
            // The reader carries the client's own error inside an I/O error.
            let why = ureq::Error::from(why);
            format!("could not read {url}: {}", failure_cause(&why))
        })?;
    if read as u64 > cap {
        return Err(format!("{url} is larger than this installer accepts"));
    }
    Ok(body)
}

/// Why a download failed, as a class.
///
/// THE TEXT IS OURS, NEVER THE CLIENT'S: fixed words, an HTTP status number and
/// the operating system's sentence for its own error code. A `ureq::Error` can
/// hold an address — a redirect's `Location` header, or the address a redirect
/// led to — and GitHub signs that address with a token in its query. So nothing
/// here formats the error, or a string it holds.
fn failure_cause(why: &ureq::Error) -> String {
    match why {
        ureq::Error::StatusCode(code) => format!("HTTP status {code}"),
        // `Timeout` prints one fixed phrase per phase.
        ureq::Error::Timeout(phase) => format!("{phase} timeout"),
        ureq::Error::HostNotFound => "DNS lookup failed".to_owned(),
        ureq::Error::Io(why) => io_cause(why),
        ureq::Error::Rustls(why) => tls_cause(why).to_owned(),
        // A `&'static str` of the client's: no address can be in it.
        ureq::Error::Tls(what) => format!("TLS error: {what}"),
        ureq::Error::TooManyRedirects => "too many redirects".to_owned(),
        ureq::Error::RedirectFailed => "redirect failed".to_owned(),
        ureq::Error::RequireHttpsOnly(_) => "refused a non-https address".to_owned(),
        ureq::Error::BadUri(_) => "bad address".to_owned(),
        ureq::Error::Protocol(_) => "HTTP protocol error".to_owned(),
        ureq::Error::LargeResponseHeader(..) => "response header too large".to_owned(),
        ureq::Error::ConnectionFailed => "connection failed".to_owned(),
        // `ureq::Error` is `#[non_exhaustive]`.
        _ => "unclassified client error".to_owned(),
    }
}

/// [`failure_cause`] for what reaches the client as an I/O error.
fn io_cause(why: &std::io::Error) -> String {
    // A handshake's own failure arrives inside an I/O error.
    if let Some(tls) = why
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        return tls_cause(tls).to_owned();
    }
    // std gives a failed name lookup no `ErrorKind` of its own, only this text.
    if why
        .to_string()
        .starts_with("failed to lookup address information")
    {
        return "DNS lookup failed".to_owned();
    }
    match why.raw_os_error() {
        Some(_) => format!("I/O error: {why}"),
        None => format!("I/O error: {:?}", why.kind()),
    }
}

/// [`failure_cause`] for a TLS failure: a rejected certificate, or anything else.
fn tls_cause(why: &rustls::Error) -> &'static str {
    if matches!(why, rustls::Error::InvalidCertificate(_)) {
        "TLS certificate rejected"
    } else {
        "TLS error"
    }
}

// ─── extraction ──────────────────────────────────────────────────────────

/// A PRODUCT CROSSING of `clippy.toml`'s `Command` deny — the archive door.
fn tar(args: &[&str]) -> std::io::Result<std::process::Output> {
    #[allow(
        clippy::disallowed_types,
        reason = "upgrade's archive door: `tar` lists and extracts the downloaded bundle, and the listing is proven before the extraction runs — a tar crate would be a dependency for one call"
    )]
    let mut command = std::process::Command::new("tar");
    command.args(args).output()
}

/// A directory this process owns, removed when it is dropped.
struct Scratch(PathBuf);

impl Scratch {
    /// Create one under the system temp directory.
    fn new() -> Result<Self, String> {
        let base = std::env::temp_dir();
        for attempt in 0..64_u32 {
            let path = base.join(format!("ae-upgrade.{}.{attempt}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(why) => return Err(format!("could not create a scratch directory: {why}")),
            }
        }
        Err("could not create a scratch directory".to_owned())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Through the chokepoint: an extracted bundle root is 0555, and a 0555
        // directory refuses the unlink of its own entries.
        let _ = crate::install::remove_private_tree(&self.0);
    }
}

// ─── the command ─────────────────────────────────────────────────────────

/// `ae upgrade` — refuse an argv, fetch, verify, publish.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn run(
    tail: &[String],
    out: &mut impl std::io::Write,
    err: &mut impl std::io::Write,
) -> crate::error::Result<u8> {
    if !tail.is_empty() {
        writeln!(err, "{USAGE}")?;
        writeln!(err, "{USAGE_DETAIL}")?;
        err.flush()?;
        return Ok(crate::entry::EXIT_USAGE);
    }
    let Some(home) = crate::doors::home() else {
        writeln!(err, "ae: HOME is not set, so there is nowhere to install.")?;
        err.flush()?;
        return Ok(crate::entry::EXIT_USAGE);
    };
    // BEFORE THE DOWNLOAD AND BEFORE ANY MUTATION. A publish is `$HOME`-pinned
    // end to end, and it is not only a file copy: it migrates, repoints and
    // relinks every placeable session under `$HOME/.ae`, reports and skips
    // stopped unplaceable ones, then deletes version directories there. A
    // checkout run whose state root is somewhere else —
    // `ae-dev` is the whole point of that door — would therefore reach straight
    // past its own namespace into the real fleet. That was documented and not
    // prevented, which is not good enough now that a publish writes across the
    // session fleet it finds.
    if let Some(escape) = namespace_escape(&home) {
        writeln!(err, "{escape}")?;
        err.flush()?;
        return Ok(crate::entry::EXIT_USAGE);
    }
    let pin = match Pin::parse(crate::doors::target_version().as_deref()) {
        Ok(pin) => pin,
        Err(why) => {
            writeln!(err, "ae: {why}")?;
            err.flush()?;
            return Ok(crate::entry::EXIT_FAILED);
        }
    };
    match upgrade(&home, &pin, out) {
        Ok(ManualOutcome::Published(published)) => {
            for note in &published.notes {
                writeln!(out, "ae: {note}")?;
            }
            writeln!(
                out,
                "ae: installed {} under {}",
                published.version,
                published.version_dir.display()
            )?;
            out.flush()?;
            Ok(0)
        }
        Ok(ManualOutcome::AlreadyCurrent) => {
            out.flush()?;
            Ok(0)
        }
        Err(why) => {
            writeln!(err, "ae: {why}")?;
            err.flush()?;
            crate::error::with_status(crate::entry::EXIT_FAILED, out.flush())?;
            Ok(crate::entry::EXIT_FAILED)
        }
    }
}

/// The refusal a checkout run earns when its state root is not the one a
/// publish would write to, or `None` when the two agree.
///
/// Only the CHECKOUT shape can differ: an installed ae ignores `AE_HOME`
/// outright, and the bootstrap runs the bundle's own core with a plain `$HOME`.
/// So this refuses exactly the case where an operator pointed ae at a second
/// namespace and then asked it to upgrade — and it names both roots, because
/// the whole confusion is that they are not the same.
fn namespace_escape(home: &Path) -> Option<String> {
    let shape = crate::shape::current();
    if !shape.honours_environment() {
        return None;
    }
    let pinned = home.join(".ae");
    let effective = crate::doors::state_root(shape)?;
    if effective == pinned {
        return None;
    }
    Some(format!(
        "ae: refusing to upgrade — this is a checkout build whose state root is {}, \
         but a publish always writes to {} and would migrate, repoint and prune the \
         sessions THERE.\nae: run the installed ae ({}) to upgrade it, or unset AE_HOME.",
        effective.display(),
        pinned.display(),
        home.join(".local").join("bin").join("ae").display()
    ))
}

/// The manual answer after discovery: a publication, or proof there was
/// nothing to do. [`AutomaticInstall`] stays the downloaded core's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManualOutcome {
    Published(crate::install::Published),
    AlreadyCurrent,
}

/// Download, verify, extract, publish.
fn upgrade(home: &Path, pin: &Pin, out: &mut impl std::io::Write) -> Result<ManualOutcome, String> {
    upgrade_with(home, pin, current_platform()?, out, &mut fetch_network)
}

/// Manual path with injected network, so tests prove the refusal offline.
fn upgrade_with(
    home: &Path,
    pin: &Pin,
    platform: &str,
    out: &mut impl std::io::Write,
    fetcher: &mut impl FnMut(&str, u64, Duration) -> Result<Vec<u8>, String>,
) -> Result<ManualOutcome, String> {
    let paths = crate::install::fixed_paths(home)?;
    // BEFORE anything is written, locked or fetched: an old pin is refused
    // here, while refusing is still free.
    if let Some(refusal) = instance_floor(pin, &paths) {
        return Err(refusal);
    }
    crate::install::prepare_home(&paths)?;
    let _held = crate::autoupgrade::lock(&paths.home, crate::autoupgrade::MANUAL_LOCK_WAIT)
        .map_err(|why| {
            format!(
                "another ae upgrade or automatic check is in progress: {why}; retry in a few minutes"
            )
        })?;
    let candidate = discover_manual_with(pin, platform, fetcher)?;
    // Unpinned latest not newer than installed stops here: no archive, no publish, no
    // restarts. A pin or unreadable pointer proceeds (explicit / repair). Args are
    // compare_versions(candidate, installed): Less|Equal stops; None unreachable.
    if *pin == Pin::Latest
        && let Ok(installed) = crate::install::current_public_version(&paths)
        && matches!(
            crate::install::compare_versions(candidate.version(), &installed),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        )
    {
        let _ = writeln!(
            out,
            "ae: latest release {} (releases/latest, fetched just now) is not newer than what is \
             installed ({installed}): already current, nothing to do.",
            candidate.version()
        );
        let _ = writeln!(
            out,
            "ae: a release published minutes ago may lag the latest alias; retry it pinned: \
             AE_VERSION=<calver> ae upgrade."
        );
        return Ok(ManualOutcome::AlreadyCurrent);
    }
    let _ = writeln!(out, "ae upgrade: fetching {}", candidate.archive);
    let _ = out.flush();
    let prepared = prepare_with(candidate, fetcher)?;
    delegate(&prepared.root, home, prepared.version(), false).and_then(|answer| match answer {
        AutomaticInstall::Published(published) => Ok(ManualOutcome::Published(published)),
        AutomaticInstall::Superseded { .. } => {
            Err("manual upgrade unexpectedly used the automatic version guard".to_owned())
        }
    })
}

/// The refusal a pin at or below [`INSTANCE_UNAWARE_LAST`] earns while named
/// instances are not PROVED absent, or `None`.
fn instance_floor(pin: &Pin, paths: &crate::install::Paths) -> Option<String> {
    let Pin::Exact(version) = pin else {
        return None;
    };
    let newer = crate::install::compare_versions(version, INSTANCE_UNAWARE_LAST)
        == Some(std::cmp::Ordering::Greater);
    if newer || crate::install::instances_absent(paths) {
        return None;
    }
    Some(format!(
        "refusing AE_VERSION={version}: ae {INSTANCE_UNAWARE_LAST} and older publish only the \
         default instance, and {} exists or cannot be proved absent — that core would leave \
         every named instance behind and prune the versions they use. Pin a version newer \
         than {INSTANCE_UNAWARE_LAST}.",
        paths.home.join(crate::instance::INSTANCES).display()
    ))
}

/// Automatic discovery is always latest and has a foreground-safe deadline.
pub(crate) fn discover_automatic() -> Result<Candidate, String> {
    discover_automatic_with(current_platform()?, &mut fetch_network)
}

fn discover_manual_with(
    pin: &Pin,
    platform: &str,
    fetcher: &mut impl FnMut(&str, u64, Duration) -> Result<Vec<u8>, String>,
) -> Result<Candidate, String> {
    discover_with(pin, platform, TIMEOUT_GLOBAL, fetcher)
}

fn discover_automatic_with(
    platform: &str,
    fetcher: &mut impl FnMut(&str, u64, Duration) -> Result<Vec<u8>, String>,
) -> Result<Candidate, String> {
    discover_with(&Pin::Latest, platform, TIMEOUT_LATEST_MANIFEST, fetcher)
}

fn discover_with(
    pin: &Pin,
    platform: &str,
    manifest_timeout: Duration,
    fetcher: &mut impl FnMut(&str, u64, Duration) -> Result<Vec<u8>, String>,
) -> Result<Candidate, String> {
    let release_ref = pin.release_ref();
    let manifest_url = asset_url(&release_ref, MANIFEST);
    let manifest_bytes = fetcher(&manifest_url, MAX_MANIFEST_BYTES, manifest_timeout)?;
    let manifest = String::from_utf8(manifest_bytes)
        .map_err(|_| format!("{manifest_url} is not a text manifest"))?;
    let version = match pin {
        Pin::Latest => latest_version(&manifest, platform)?,
        Pin::Exact(version) => version.clone(),
    };
    let archive = archive_name(&version, platform);
    let expected_digest = expected_digest(&manifest, &archive)?;
    // The manifest may move; the candidate it named may not.
    let archive_url = asset_url(&format!("v{version}"), &archive);
    Ok(Candidate {
        version,
        platform: platform.to_owned(),
        archive,
        expected_digest,
        archive_url,
    })
}

/// Download, digest-check and extract one already-discovered candidate.
pub(crate) fn prepare(candidate: Candidate) -> Result<PreparedRelease, String> {
    prepare_with(candidate, &mut fetch_network)
}

fn prepare_with(
    candidate: Candidate,
    fetcher: &mut impl FnMut(&str, u64, Duration) -> Result<Vec<u8>, String>,
) -> Result<PreparedRelease, String> {
    let archive_bytes = fetcher(&candidate.archive_url, MAX_ARCHIVE_BYTES, TIMEOUT_GLOBAL)?;
    if crate::install::sha256_hex(&archive_bytes) != candidate.expected_digest {
        return Err(format!(
            "checksum mismatch for {}; nothing was installed",
            candidate.archive
        ));
    }
    let scratch = Scratch::new()?;
    let archive_path = scratch.path().join(&candidate.archive);
    std::fs::write(&archive_path, &archive_bytes)
        .map_err(|why| format!("could not stage {}: {why}", candidate.archive))?;
    let root_name = format!("ae-{}-{}", candidate.version, candidate.platform);
    extract(&archive_path, scratch.path(), &root_name)?;
    let root = scratch.path().join(root_name);
    Ok(PreparedRelease {
        candidate,
        root,
        _scratch: scratch,
    })
}

/// Hand the extracted bundle to ITS OWN core, exactly as the bootstrap does.
///
/// THE PUBLISH BELONGS TO THE NEW CORE, not to this one. A publish is not a
/// file copy: it steps every session's meta through the migration chain. The
/// steps for versions N..M live in the core being INSTALLED — this process only
/// knows the chain as of its own release, so an in-process `install_from` would
/// migrate tomorrow's sessions with yesterday's rules, and on the first real
/// schema change would simply have no step to run.
///
/// The core is trusted the same way `install` trusts it: the archive was
/// checksummed against the release manifest before extraction, the listing was
/// proved to name nothing but its own members, and the core re-verifies every
/// member's digest before it publishes anything. Running it is also not a new
/// capability — [`crate::install::verify`] already runs a bundle core to ask
/// its version.
///
/// A core too old to know `_install` would fail here; none ever was, because
/// `_install` predates `upgrade`.
fn delegate(
    root: &Path,
    home: &Path,
    version: &str,
    newer_only: bool,
) -> Result<AutomaticInstall, String> {
    let core = root.join(crate::shape::CORE);
    let out = run_core(&core, root, home, newer_only)
        .map_err(|why| format!("could not run the new core: {why}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        // The new core's own refusal, verbatim: it named the session, the
        // journal or the digest that stopped it, and rewording that here would
        // lose the only thing the operator can act on.
        let said = stderr.trim();
        return Err(if said.is_empty() {
            format!("the new core refused the install ({})", out.status)
        } else {
            said.to_owned()
        });
    }
    // Its notes are the operator's, and the caller prints them. The `ae: `
    // prefix is this process's own convention, added when they are printed.
    if newer_only
        && let Some(line) = stdout
            .lines()
            .find_map(|line| line.strip_prefix("ae: automatic candidate "))
        && let Some((candidate, current)) = line.split_once(" skipped; current ae is ")
    {
        return Ok(AutomaticInstall::Superseded {
            candidate: candidate.to_owned(),
            current: current.to_owned(),
        });
    }
    let notes = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("ae: "))
        .filter(|line| !line.starts_with("installed "))
        .map(ToOwned::to_owned)
        .collect();
    Ok(AutomaticInstall::Published(crate::install::Published {
        version_dir: home.join(".ae").join(crate::shape::VERSIONS).join(version),
        version: version.to_owned(),
        notes,
    }))
}

/// Hand an automatic candidate to its own core with the late newer-only flag.
pub(crate) fn delegate_automatic(
    prepared: &PreparedRelease,
    home: &Path,
) -> Result<AutomaticInstall, String> {
    delegate(&prepared.root, home, prepared.version(), true)
}

/// A PRODUCT CROSSING of `clippy.toml`'s `Command` deny — the handover door.
fn run_core(
    core: &Path,
    root: &Path,
    home: &Path,
    newer_only: bool,
) -> std::io::Result<std::process::Output> {
    #[allow(
        clippy::disallowed_types,
        reason = "upgrade's handover door: the digest-verified new core performs its own publish, because the migration chain that publish runs belongs to the version being installed"
    )]
    let mut command = std::process::Command::new(core);
    command
        .arg(crate::cli::INSTALL)
        .arg("--from")
        .arg(root)
        .env("HOME", home);
    if newer_only {
        command.arg(crate::install::NEWER_ONLY);
    }
    command.output()
}

/// List, prove, then unpack.
fn extract(archive: &Path, into: &Path, root: &str) -> Result<(), String> {
    let archive = archive.to_string_lossy().into_owned();
    let into_text = into.to_string_lossy().into_owned();
    let listing = tar(&["-tzf", &archive]).map_err(|why| format!("could not run tar: {why}"))?;
    if !listing.status.success() {
        return Err("the archive is not a readable gzip tarball".to_owned());
    }
    entries_ok(&String::from_utf8_lossy(&listing.stdout), root)?;
    let unpacked = tar(&["-xzf", &archive, "-C", &into_text])
        .map_err(|why| format!("could not run tar: {why}"))?;
    if !unpacked.status.success() {
        return Err("archive extraction failed".to_owned());
    }
    Ok(())
}

// `#[path = ""]`: the nested `#[path]` children below resolve from src/, not src/l3_services/upgrade/tests/.
#[cfg(test)]
#[path = ""]
mod tests {
    use super::*;

    #[path = "../../tests/it/aeinstance_p2_upgrade.rs"]
    mod aeinstance_p2_upgrade;

    #[test]
    fn the_instance_floor_never_claims_a_release_this_build_has_not_reached() {
        assert!(crate::install::is_version(INSTANCE_UNAWARE_LAST));
        assert_ne!(
            crate::install::compare_versions(INSTANCE_UNAWARE_LAST, crate::shape::VERSION),
            Some(std::cmp::Ordering::Greater)
        );
    }

    #[test]
    fn only_the_two_published_platforms_have_a_bundle_name() {
        assert_eq!(platform("macos", "aarch64"), Ok("darwin-arm64"));
        assert_eq!(platform("linux", "x86_64"), Ok("linux-x86_64-musl"));
        for (os, arch) in [
            ("macos", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
        ] {
            assert!(platform(os, arch).is_err(), "accepted {os}/{arch}");
        }
    }

    #[test]
    fn an_argv_is_a_usage_error_before_anything_is_fetched() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&["2026.9.1".to_owned()], &mut out, &mut err).expect("writes");
        assert_eq!(code, crate::entry::EXIT_USAGE);
        assert!(out.is_empty(), "nothing is fetched");
        let text = String::from_utf8(err).expect("utf8");
        assert!(text.contains(USAGE), "{text}");
        assert!(text.contains("AE_VERSION"), "{text}");
    }

    #[test]
    fn the_pin_accepts_a_calver_with_or_without_its_v_and_nothing_else() {
        assert_eq!(Pin::parse(None), Ok(Pin::Latest));
        assert_eq!(Pin::parse(Some("")), Ok(Pin::Latest));
        assert_eq!(
            Pin::parse(Some("v2026.9.1")),
            Ok(Pin::Exact("2026.9.1".to_owned()))
        );
        assert_eq!(
            Pin::parse(Some("2026.9.1")),
            Ok(Pin::Exact("2026.9.1".to_owned()))
        );
        assert!(Pin::parse(Some("bad")).is_err());
        assert_eq!(Pin::Latest.release_ref(), "latest");
        assert_eq!(Pin::Exact("2026.9.1".to_owned()).release_ref(), "v2026.9.1");
    }

    #[test]
    fn the_release_manifest_answers_which_version_and_which_digest() {
        let manifest = format!(
            "{0}  ae-2026.9.1-darwin-arm64.tar.gz\n{1}  ae-2026.9.1-linux-x86_64-musl.tar.gz\n",
            "a".repeat(64),
            "b".repeat(64)
        );
        assert_eq!(
            latest_version(&manifest, "darwin-arm64"),
            Ok("2026.9.1".to_owned())
        );
        assert!(latest_version(&manifest, "linux-aarch64-musl").is_err());
        assert_eq!(
            expected_digest(&manifest, "ae-2026.9.1-linux-x86_64-musl.tar.gz"),
            Ok("b".repeat(64))
        );
        assert!(expected_digest(&manifest, "ae-2026.9.2-darwin-arm64.tar.gz").is_err());
        // A malformed digest is missing, not accepted: a short hex string would
        // otherwise be compared against a real one and always disagree, which
        // reads as tampering rather than as a broken manifest.
        assert!(
            expected_digest(
                "dead  ae-1.2.3-darwin-arm64.tar.gz\n",
                "ae-1.2.3-darwin-arm64.tar.gz"
            )
            .is_err()
        );
    }

    #[test]
    fn an_archive_that_names_anything_but_its_own_members_is_refused() {
        let root = "ae-2026.9.1-darwin-arm64";
        assert!(
            entries_ok(
                &format!("{root}/\n{root}/ae-core\n{root}/install\n{root}/SHA256SUMS\n"),
                root
            )
            .is_ok()
        );
        for hostile in [
            format!("{root}/\n{root}/../../etc/passwd\n"),
            format!("{root}/\n/etc/passwd\n"),
            format!("{root}/\n{root}/extra\n"),
            "other/\nother/ae-core\n".to_owned(),
        ] {
            assert!(
                entries_ok(&hostile, root).is_err(),
                "accepted a hostile listing: {hostile}"
            );
        }
    }

    #[test]
    fn latest_discovery_is_bounded_and_pins_the_archive_to_its_tag() {
        let digest = "a".repeat(64);
        let manifest = format!("{digest}  ae-2026.10.2-darwin-arm64.tar.gz\n");
        let mut calls = Vec::new();
        let candidate = discover_automatic_with("darwin-arm64", &mut |url, cap, timeout| {
            calls.push((url.to_owned(), cap, timeout));
            Ok(manifest.as_bytes().to_vec())
        })
        .expect("candidate");
        assert_eq!(candidate.version(), "2026.10.2");
        assert_eq!(
            candidate.archive_url,
            "https://github.com/clemens33/ae/releases/download/v2026.10.2/ae-2026.10.2-darwin-arm64.tar.gz",
            "latest is only discovery; archive is immutable"
        );
        assert_eq!(
            calls,
            vec![(
                "https://github.com/clemens33/ae/releases/latest/download/SHA256SUMS".to_owned(),
                MAX_MANIFEST_BYTES,
                TIMEOUT_LATEST_MANIFEST
            )]
        );
    }

    #[test]
    fn the_latest_manifest_budget_covers_a_slow_network_and_ends_inside_the_manual_wait() {
        let budget = TIMEOUT_LATEST_MANIFEST;
        assert!(budget >= Duration::from_secs(10), "{budget:?}");
        assert!(budget < crate::autoupgrade::MANUAL_LOCK_WAIT, "{budget:?}");
    }

    #[test]
    fn manual_latest_discovery_keeps_the_full_transfer_budget() {
        let digest = "a".repeat(64);
        let manifest = format!("{digest}  ae-2026.10.2-darwin-arm64.tar.gz\n");
        let candidate = discover_manual_with(&Pin::Latest, "darwin-arm64", &mut |_, _, timeout| {
            assert_eq!(timeout, TIMEOUT_GLOBAL);
            Ok(manifest.as_bytes().to_vec())
        })
        .expect("candidate");
        assert_eq!(candidate.version(), "2026.10.2");
    }

    #[test]
    fn exact_discovery_uses_the_tag_for_manifest_and_archive() {
        let digest = "b".repeat(64);
        let manifest = format!("{digest}  ae-2026.9.7-linux-x86_64-musl.tar.gz\n");
        let mut called = String::new();
        let candidate = discover_manual_with(
            &Pin::Exact("2026.9.7".to_owned()),
            "linux-x86_64-musl",
            &mut |url, _, timeout| {
                called = url.to_owned();
                assert_eq!(timeout, TIMEOUT_GLOBAL);
                Ok(manifest.as_bytes().to_vec())
            },
        )
        .expect("candidate");
        assert_eq!(
            called,
            "https://github.com/clemens33/ae/releases/download/v2026.9.7/SHA256SUMS"
        );
        assert_eq!(
            candidate.archive_url,
            "https://github.com/clemens33/ae/releases/download/v2026.9.7/ae-2026.9.7-linux-x86_64-musl.tar.gz"
        );
    }

    fn home_fixture(tag: &str, installed: Option<&str>) -> PathBuf {
        let home = std::env::temp_dir().join(format!("ae-upgrade-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("fixture home");
        if let Some(version) = installed {
            let dir = home.join(".ae").join("versions").join(version);
            std::fs::create_dir_all(&dir).expect("version dir");
            let bin = home.join(".local").join("bin");
            std::fs::create_dir_all(&bin).expect("bin");
            std::os::unix::fs::symlink(dir.join(crate::shape::CORE), bin.join("ae")).expect("link");
        }
        home
    }

    fn manifest_for(version: &str, platform: &str) -> Vec<u8> {
        format!("{}  ae-{version}-{platform}.tar.gz\n", "a".repeat(64)).into_bytes()
    }

    #[test]
    fn unpinned_latest_not_newer_fetches_only_the_manifest() {
        for (tag, installed, latest) in [
            ("equal", "2026.9.150", "2026.9.150"),
            ("older", "2026.9.151", "2026.9.150"),
        ] {
            let home = home_fixture(tag, Some(installed));
            let manifest = manifest_for(latest, "darwin-arm64");
            let mut calls = 0;
            let mut out = Vec::new();
            let outcome = upgrade_with(
                &home,
                &Pin::Latest,
                "darwin-arm64",
                &mut out,
                &mut |url, _, _| {
                    calls += 1;
                    assert!(
                        url.ends_with("/releases/latest/download/SHA256SUMS"),
                        "reinstall: {url}"
                    );
                    Ok(manifest.clone())
                },
            )
            .expect("already current is success");
            assert_eq!(outcome, ManualOutcome::AlreadyCurrent, "{tag}");
            assert_eq!(calls, 1, "{tag}");
            assert_eq!(
                String::from_utf8(out).expect("utf8"),
                format!(
                    "ae: latest release {latest} (releases/latest, fetched just now) is not newer than what is installed ({installed}): already current, nothing to do.\nae: a release published minutes ago may lag the latest alias; retry it pinned: AE_VERSION=<calver> ae upgrade.\n"
                ),
                "{tag}"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn upgrades_that_proceed_reach_the_archive() {
        for (tag, pin_latest, installed, latest) in [
            ("nolink", true, None, "2026.9.150"),
            ("newer", true, Some("2026.9.150"), "2026.9.151"),
            ("pinned", false, Some("2026.9.150"), "2026.9.150"),
        ] {
            let home = home_fixture(tag, installed);
            let manifest = manifest_for(latest, "darwin-arm64");
            let pin = if pin_latest {
                Pin::Latest
            } else {
                Pin::Exact(latest.to_owned())
            };
            let mut urls = Vec::new();
            let mut out = Vec::new();
            let failed = upgrade_with(&home, &pin, "darwin-arm64", &mut out, &mut |url, _, _| {
                urls.push(url.to_owned());
                if url.ends_with(MANIFEST) {
                    Ok(manifest.clone())
                } else {
                    Ok(b"not the recorded archive".to_vec())
                }
            })
            .err()
            .unwrap_or_default();
            assert_eq!(urls.len(), 2, "{tag} reaches the archive");
            assert!(urls[0].ends_with("/SHA256SUMS"), "{tag}");
            assert!(
                urls[0].contains(if pin_latest { "latest/" } else { "download/v" }),
                "{tag}"
            );
            assert!(
                urls[1].contains(&format!("/releases/download/v{latest}/")),
                "{tag}"
            );
            assert!(failed.contains("checksum mismatch"), "{tag}: {failed}");
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn a_bad_archive_digest_refuses_before_scratch_or_extraction() {
        let candidate = Candidate {
            version: "2026.10.2".to_owned(),
            platform: "darwin-arm64".to_owned(),
            archive: "ae-2026.10.2-darwin-arm64.tar.gz".to_owned(),
            expected_digest: "0".repeat(64),
            archive_url: "https://example.invalid/archive".to_owned(),
        };
        let mut calls = 0;
        let failed = prepare_with(candidate, &mut |_, cap, timeout| {
            calls += 1;
            assert_eq!(cap, MAX_ARCHIVE_BYTES);
            assert_eq!(timeout, TIMEOUT_GLOBAL);
            Ok(b"not the recorded archive".to_vec())
        })
        .err()
        .unwrap_or_default();
        assert_eq!(calls, 1);
        assert!(failed.contains("checksum mismatch"), "{failed}");
    }

    // ─── why a fetch failed ─────────────────────────────────────────────

    /// The token a signed redirect carries in its query. No message may hold it.
    const SECRET: &str = "s3cr3t-signature";
    /// A timeout no test expects to reach.
    const LONG: Duration = Duration::from_secs(10);
    /// A timeout a test expects to reach.
    const SHORT: Duration = Duration::from_millis(300);

    /// What the loopback fixture does once it has answered a connection.
    #[derive(Clone, Copy)]
    enum Then {
        Close,
        /// Stay silent until the client hangs up.
        Hold,
    }

    /// A loopback server that gives one connection per item of `answers`, in
    /// order. Returns its `host:port`.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test fixture: a loopback server the client under test calls"
    )]
    fn serve(answers: Vec<(Vec<u8>, Then)>) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback");
        let address = listener.local_addr().expect("address").to_string();
        std::thread::spawn(move || {
            for (answer, then) in answers {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .expect("read timeout");
                // One request head, or one TLS hello, is one loopback read.
                let _ = stream.read(&mut [0_u8; 8 << 10]);
                // The client may hang up first; that is its right.
                let _ = stream.write_all(&answer);
                if matches!(then, Then::Hold) {
                    let _ = stream.read(&mut [0_u8; 1]);
                }
            }
        });
        address
    }

    /// A loopback `host:port` nothing listens on.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test fixture: bound and dropped at once, to learn a closed port"
    )]
    fn closed_address() -> String {
        std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("loopback")
            .to_string()
    }

    /// One response without a body that closes its connection.
    fn reply(status: &str, headers: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status}\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes()
    }

    /// The production client's shape without https-only, for a plain loopback
    /// endpoint.
    fn plain_agent(response: Duration, body: Duration) -> ureq::Agent {
        ureq::Agent::from(
            ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(3)
                .timeout_recv_response(Some(response))
                .timeout_recv_body(Some(body))
                .timeout_global(Some(Duration::from_secs(30)))
                .build(),
        )
    }

    /// The whole message `fetch` gives, checked against the one expected and for
    /// any trace of an address other than the one asked for.
    fn assert_failure(client: &ureq::Agent, url: &str, verb: &str, cause: &str) {
        let message = fetch(client, url, MAX_MANIFEST_BYTES).expect_err("the fetch fails");
        assert_eq!(message, format!("could not {verb} {url}: {cause}"));
        assert!(
            !message.contains('?') && !message.contains(SECRET),
            "{message}"
        );
    }

    #[test]
    fn a_refused_status_names_its_code() {
        for (status, cause) in [
            ("404 Not Found", "HTTP status 404"),
            ("503 Service Unavailable", "HTTP status 503"),
        ] {
            let url = format!(
                "http://{}/asset",
                serve(vec![(reply(status, ""), Then::Close)])
            );
            assert_failure(&plain_agent(LONG, LONG), &url, "fetch", cause);
        }
    }

    #[test]
    fn a_failure_behind_a_redirect_names_no_signed_address() {
        let store = serve(vec![(reply("403 Forbidden", ""), Then::Close)]);
        let location = format!("Location: http://{store}/blob?se=2026&sig={SECRET}\r\n");
        let url = format!(
            "http://{}/asset",
            serve(vec![(reply("302 Found", &location), Then::Close)])
        );
        assert_failure(&plain_agent(LONG, LONG), &url, "fetch", "HTTP status 403");
    }

    #[test]
    fn a_redirect_the_client_cannot_read_names_no_signed_address() {
        let mut answer =
            format!("HTTP/1.1 302 Found\r\nLocation: http://example.invalid/blob?sig={SECRET}")
                .into_bytes();
        // A byte that is legal in a header and not in an address.
        answer.push(0xff);
        answer.extend_from_slice(b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let url = format!("http://{}/asset", serve(vec![(answer, Then::Close)]));
        assert_failure(
            &plain_agent(LONG, LONG),
            &url,
            "fetch",
            "HTTP protocol error",
        );
    }

    #[test]
    fn a_redirect_loop_is_named() {
        let hop = reply("302 Found", &format!("Location: /asset?sig={SECRET}\r\n"));
        let url = format!("http://{}/asset", serve(vec![(hop, Then::Close); 4]));
        assert_failure(
            &plain_agent(LONG, LONG),
            &url,
            "fetch",
            "too many redirects",
        );
    }

    #[test]
    fn a_silent_server_names_the_response_timeout() {
        let url = format!("http://{}/asset", serve(vec![(Vec::new(), Then::Hold)]));
        assert_failure(
            &plain_agent(SHORT, LONG),
            &url,
            "fetch",
            "receive response timeout",
        );
    }

    #[test]
    fn the_real_client_names_its_global_deadline() {
        let url = format!("https://{}/asset", serve(vec![(Vec::new(), Then::Hold)]));
        assert_failure(&agent(SHORT), &url, "fetch", "global timeout");
    }

    #[test]
    fn the_real_client_names_a_tls_failure() {
        let plaintext = reply("400 Bad Request", "");
        let url = format!("https://{}/asset", serve(vec![(plaintext, Then::Hold)]));
        assert_failure(&agent(LONG), &url, "fetch", "TLS error");
    }

    #[test]
    fn the_real_client_names_a_refused_connection() {
        let url = format!("https://{}/asset", closed_address());
        assert_failure(&agent(LONG), &url, "fetch", "I/O error: ConnectionRefused");
    }

    #[test]
    fn the_real_client_names_a_plaintext_refusal() {
        // Through the seam the product calls, so no test agent stands in.
        assert_eq!(
            fetch_network("http://127.0.0.1:1/asset", MAX_MANIFEST_BYTES, LONG),
            Err("could not fetch http://127.0.0.1:1/asset: refused a non-https address".to_owned())
        );
    }

    #[test]
    fn a_body_is_taken_up_to_its_cap_and_refused_past_it() {
        let whole =
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfour".to_vec();
        let url = format!(
            "http://{}/asset",
            serve(vec![(whole.clone(), Then::Close), (whole, Then::Close)])
        );
        let client = plain_agent(LONG, LONG);
        assert_eq!(fetch(&client, &url, 4), Ok(b"four".to_vec()));
        assert_eq!(
            fetch(&client, &url, 3),
            Err(format!("{url} is larger than this installer accepts"))
        );
    }

    #[test]
    fn what_no_loopback_server_can_raise_is_named_without_its_address() {
        use std::net::ToSocketAddrs as _;
        let signed = || format!("https://store.example.invalid/blob?sig={SECRET}");
        let rejected =
            || rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        // std's own lookup error, from a name too long to be asked about.
        let lookup = ("a".repeat(300), 443_u16)
            .to_socket_addrs()
            .expect_err("no such name");
        let os = std::io::Error::from_raw_os_error(2);
        for (why, cause) in [
            (ureq::Error::HostNotFound, "DNS lookup failed"),
            (ureq::Error::Io(lookup), "DNS lookup failed"),
            (
                ureq::Error::Io(os),
                "I/O error: No such file or directory (os error 2)",
            ),
            (
                ureq::Error::Timeout(ureq::Timeout::Resolve),
                "resolve timeout",
            ),
            (
                ureq::Error::Timeout(ureq::Timeout::Connect),
                "connect timeout",
            ),
            (ureq::Error::Rustls(rejected()), "TLS certificate rejected"),
            (
                ureq::Error::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    rejected(),
                )),
                "TLS certificate rejected",
            ),
            (
                ureq::Error::Rustls(rustls::Error::HandshakeNotComplete),
                "TLS error",
            ),
            (
                ureq::Error::Tls("no server name"),
                "TLS error: no server name",
            ),
            (ureq::Error::RedirectFailed, "redirect failed"),
            (ureq::Error::BadUri(signed()), "bad address"),
            (
                ureq::Error::RequireHttpsOnly(signed()),
                "refused a non-https address",
            ),
            (ureq::Error::ConnectionFailed, "connection failed"),
            (
                ureq::Error::LargeResponseHeader(2, 1),
                "response header too large",
            ),
            (
                ureq::Error::Other(signed().into()),
                "unclassified client error",
            ),
        ] {
            assert_eq!(failure_cause(&why), cause);
        }
    }

    #[test]
    fn a_body_that_stops_short_names_why() {
        let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nonly-this"
            .to_vec();
        for (then, client, cause) in [
            (
                Then::Close,
                plain_agent(LONG, LONG),
                "I/O error: UnexpectedEof",
            ),
            (Then::Hold, plain_agent(LONG, SHORT), "receive body timeout"),
        ] {
            let url = format!("http://{}/asset", serve(vec![(cut.clone(), then)]));
            assert_failure(&client, &url, "read", cause);
        }
    }
}
