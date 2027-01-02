//! `_install --from <dir>` — publish a verified bundle as the current `ae`.
//!
//! The `install` bootstrap downloads a bundle, checks it against the release
//! manifest, extracts it, and runs the core it just unpacked. Everything after
//! that — the
//! member proof, the version directory, its modes, the command link and the
//! journal that makes a half-done publish reversible — is this module, and
//! [`crate::upgrade`] reaches the same [`publish`] without a second spelling.

use std::path::{Path, PathBuf};

/// The mode both executable members and the version directory are published at.
pub const MEMBER_MODE: u32 = 0o555;

/// The manifest's mode.
pub const MANIFEST_MODE: u32 = 0o444;

/// The journal's own name, inside the ae home it describes.
pub const JOURNAL: &str = ".ae-install.journal";

/// The publisher's mutual exclusion, beside the journal.
///
/// THE JOURNAL IS NOT THIS. The journal is ROLLBACK state: it exists while the
/// publish is reversible and is removed the moment it commits. Exclusion has to
/// outlast that, because the version sweep runs AFTER the commit — and with the
/// journal as the only exclusion, publisher A could remove its journal, let
/// publisher B publish B and move the command link, and then prune with a
/// keep-set of {A}, deleting B out from under the live link. Measured with a
/// delayed-prune probe: an existing target became a missing one.
pub const LOCK: &str = ".ae-install.lock";

/// How long a publisher waits for another to finish.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_mins(1);

/// The journal's format word.
pub const JOURNAL_FORMAT: &str = "3";

/// The usage line `_install` prints when its argv is not `--from <dir>`.
pub const USAGE: &str = "Usage: ae _install --from <extracted-bundle-dir>";

/// The automatic handover's extra flag. Manual installs deliberately never
/// pass it: an operator may reinstall or downgrade, while a stale background
/// candidate may do neither.
pub const NEWER_ONLY: &str = "--newer-only";

// ─── the doors ───────────────────────────────────────────────────────────

/// The filesystem reads this module makes, each named once.
mod door {
    use std::path::Path;

    /// A member's bytes, for the digest that proves it.
    pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: a bundle member is hashed before it is published — see clippy.toml"
        )]
        let bytes = std::fs::read(path);
        bytes
    }

    /// `lstat`, never `stat`: a member that is a symlink to a mutable file
    /// outside the bundle passes every follow-test and is then published as
    /// though it were ours.
    pub fn lstat(path: &Path) -> std::io::Result<std::fs::Metadata> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: bundle members and publication destinations are classified WITHOUT following a link — see clippy.toml"
        )]
        let meta = std::fs::symlink_metadata(path);
        meta
    }

    /// The journal's text, when there is one to replay.
    pub fn read_text(path: &Path) -> std::io::Result<String> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the install journal is the record a rollback replays — see clippy.toml"
        )]
        let text = std::fs::read_to_string(path);
        text
    }

    /// Whether `path` names anything at all, link included.
    pub fn present(path: &Path) -> bool {
        lstat(path).is_ok()
    }
}

// ─── fixed paths ─────────────────────────────────────────────────────────

/// The two paths a publish touches outside the version directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// `<HOME>/.ae`.
    pub home: PathBuf,
    /// `<HOME>/.local/bin/ae`, the command link that IS the current pointer.
    pub link: PathBuf,
}

impl Paths {
    /// `<home>/versions`.
    #[must_use]
    pub fn versions(&self) -> PathBuf {
        self.home.join(crate::shape::VERSIONS)
    }

    /// `<home>/.ae-install.journal`.
    #[must_use]
    pub fn journal(&self) -> PathBuf {
        self.home.join(JOURNAL)
    }

    /// `<home>/.ae-install.lock`.
    #[must_use]
    pub fn lock(&self) -> PathBuf {
        self.home.join(LOCK)
    }
}

/// The fixed paths `$HOME` derives, or why it derives none.
///
/// # Errors
///
/// A `$HOME` that is not absolute, that carries `.`/`..`/`//`/a trailing slash,
/// that holds a newline (the journal is line-oriented), or that is itself a
/// symlink.
pub fn fixed_paths(home_var: &Path) -> Result<Paths, String> {
    let trimmed = trim_trailing_slash(home_var);
    let home = trimmed.join(".ae");
    let link = trimmed.join(".local").join("bin").join("ae");
    validate_home(&home)?;
    path_components_ok(&link, "ae command path")?;
    Ok(Paths { home, link })
}

/// Whether `<home>/instances` is PROVED absent. Only `NotFound` proves it: a
/// node of any kind, or a read that failed for any other reason, may hide a
/// named instance root.
pub(crate) fn instances_absent(paths: &Paths) -> bool {
    door::lstat(&paths.home.join(crate::instance::INSTANCES))
        .is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound)
}

/// Prepare the fixed ae home so a caller can place a lock inside it, using the
/// same symlink-resistant path checks publication itself relies on.
///
/// # Errors
///
/// The home or command destination is unsafe, or the home cannot be created.
pub(crate) fn prepare_home(paths: &Paths) -> Result<(), String> {
    validate_home(&paths.home)?;
    validate_bin_destination(&paths.link, &paths.home)?;
    mkdir_all_plain(&paths.home)?;
    // Creating the home can make a dangling ancestor of the command path live.
    validate_bin_destination(&paths.link, &paths.home)
}

/// `$HOME` with one trailing slash removed — `/` itself is left alone.
fn trim_trailing_slash(home: &Path) -> PathBuf {
    let text = home.to_string_lossy();
    if text.len() > 1 && text.ends_with('/') {
        PathBuf::from(text.trim_end_matches('/'))
    } else {
        home.to_path_buf()
    }
}

/// The path grammar every publication destination is held to.
fn path_components_ok(path: &Path, label: &str) -> Result<(), String> {
    let text = path.to_string_lossy();
    if text.contains('\n') || text.contains('\r') {
        return Err(format!("{label} must not contain a newline: {text}"));
    }
    if text.contains("//") {
        return Err(format!(
            "{label} must not contain repeated '/' separators: {text}"
        ));
    }
    if text.len() > 1 && text.ends_with('/') {
        return Err(format!("{label} must not have a trailing '/': {text}"));
    }
    if text
        .split('/')
        .any(|component| component == "." || component == "..")
    {
        return Err(format!(
            "{label} must not contain '.' or '..' path components: {text}"
        ));
    }
    Ok(())
}

/// The ae home: absolute, well-spelled, and not itself a symlink.
fn validate_home(home: &Path) -> Result<(), String> {
    path_components_ok(home, "ae home")?;
    if !home.is_absolute() {
        return Err(format!("ae home must be absolute: {}", home.display()));
    }
    if door::lstat(home).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!(
            "ae home must not itself be a symlink: {}",
            home.display()
        ));
    }
    Ok(())
}

/// The command destination: outside the home, reached through no symlinked
/// ancestor, and not a directory.
///
/// # Errors
///
/// A relative path, a bad spelling, a destination lexically or physically inside
/// the ae home, or a real directory sitting where the link belongs.
pub fn validate_bin_destination(link: &Path, home: &Path) -> Result<(), String> {
    path_components_ok(link, "ae command path")?;
    if !link.is_absolute() {
        return Err(format!(
            "ae command path must be absolute: {}",
            link.display()
        ));
    }
    if link == home || link.starts_with(home) {
        return Err(format!(
            "ae command path must not point inside the ae home: {}",
            link.display()
        ));
    }
    let parent = link
        .parent()
        .ok_or_else(|| format!("ae command path has no parent: {}", link.display()))?;
    let resolved_parent = resolve_nearest(parent);
    let resolved_home = resolve_nearest(home);
    if resolved_parent == resolved_home || resolved_parent.starts_with(&resolved_home) {
        return Err(format!(
            "ae command path resolves inside the ae home: {}",
            link.display()
        ));
    }
    // The leaf, lstat'ed and never followed: a real directory refuses, because
    // a rename onto one NESTS instead of replacing and reports success.
    if door::lstat(link).is_ok_and(|meta| meta.file_type().is_dir()) {
        return Err(format!(
            "ae command destination is a directory: {}",
            link.display()
        ));
    }
    Ok(())
}

/// How many dangling symlinks [`resolve_nearest`] will follow before it stops.
const RESOLVE_LINK_BUDGET: u8 = 8;

/// `path` with its nearest EXISTING ancestor resolved and the missing tail
/// re-appended.
fn resolve_nearest(path: &Path) -> PathBuf {
    resolve_nearest_within(path, RESOLVE_LINK_BUDGET)
}

fn resolve_nearest_within(path: &Path, budget: u8) -> PathBuf {
    let mut cursor = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !door::present(&cursor) {
        let Some(name) = cursor.file_name().map(std::ffi::OsStr::to_os_string) else {
            break;
        };
        let Some(parent) = cursor.parent().map(Path::to_path_buf) else {
            break;
        };
        tail.push(name);
        cursor = parent;
    }
    let resolved = resolve_existing(&cursor, budget);
    let mut out = resolved;
    for name in tail.iter().rev() {
        out.push(name);
    }
    out
}

/// One existing (or dangling-symlink) path, resolved as far as it can be.
fn resolve_existing(path: &Path, budget: u8) -> PathBuf {
    let is_link = door::lstat(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if is_link {
        let Ok(target) = std::fs::read_link(path) else {
            return path.to_path_buf();
        };
        let absolute = if target.is_absolute() {
            target
        } else {
            path.parent().unwrap_or(Path::new("/")).join(target)
        };
        return std::fs::canonicalize(&absolute).unwrap_or_else(|_| {
            if budget == 0 {
                absolute
            } else {
                resolve_nearest_within(&absolute, budget - 1)
            }
        });
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

// ─── the bundle ──────────────────────────────────────────────────────────

/// A bundle directory that has been proven, and the version it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The extracted bundle root.
    pub dir: PathBuf,
    /// The version its own core reports.
    pub version: String,
}

/// Whether `version` is the `CalVer` the product publishes.
#[must_use]
pub fn is_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Compare two `CalVer` words component by component without parsing them into
/// fixed-width integers. Release sequence numbers are untrusted manifest text;
/// lexical length comparison after trimming leading zeroes stays defined even
/// when a component is wider than `u128`.
#[must_use]
pub fn compare_versions(left: &str, right: &str) -> Option<std::cmp::Ordering> {
    if !is_version(left) || !is_version(right) {
        return None;
    }
    for (left, right) in left.split('.').zip(right.split('.')) {
        let left = left.trim_start_matches('0');
        let right = right.trim_start_matches('0');
        let left = if left.is_empty() { "0" } else { left };
        let right = if right.is_empty() { "0" } else { right };
        match left.len().cmp(&right.len()).then_with(|| left.cmp(right)) {
            std::cmp::Ordering::Equal => {}
            other => return Some(other),
        }
    }
    Some(std::cmp::Ordering::Equal)
}

/// SHA-256 of `bytes`, lowercase hex — the spelling both `sha256sum` and
/// `shasum -a 256` emit, and the one [`crate::shape::parse_manifest`] accepts.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        // Infallible: writing to a String cannot fail, and a `?` here would
        // make a formatting detail part of this function's contract.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Prove `dir` is a bundle, and answer with the version it carries.
///
/// # Errors
///
/// One line naming what failed: a missing, non-regular or non-executable
/// member; a manifest that does not parse or covers the wrong set; a digest
/// that disagrees; a core that will not run or reports a version that is not
/// `CalVer`.
pub fn verify(dir: &Path) -> Result<Bundle, String> {
    for name in [
        crate::shape::CORE,
        crate::shape::INSTALLER,
        crate::shape::MANIFEST,
    ] {
        let meta = door::lstat(&dir.join(name))
            .map_err(|_| format!("the bundle is missing {name}: {}", dir.display()))?;
        if !meta.file_type().is_file() {
            return Err(format!(
                "the bundle's {name} is not a regular non-symlink file"
            ));
        }
    }
    for name in [crate::shape::CORE, crate::shape::INSTALLER] {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = door::lstat(&dir.join(name))
            .map_err(|why| format!("the bundle's {name} cannot be read: {why}"))?;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(format!("the bundle's {name} is not executable"));
        }
    }
    let text = door::read_text(&dir.join(crate::shape::MANIFEST))
        .map_err(|why| format!("the bundle manifest cannot be read: {why}"))?;
    let names = crate::shape::parse_manifest(&text)
        .map_err(|why| format!("{}: {why}", crate::shape::MANIFEST))?;
    if !crate::shape::manifest_covers_members(&names) {
        return Err(format!(
            "{} does not name exactly {} and {}",
            crate::shape::MANIFEST,
            crate::shape::CORE,
            crate::shape::INSTALLER
        ));
    }
    for line in text.lines() {
        let Some((expected, name)) = line.split_once("  ") else {
            continue;
        };
        let bytes = door::read(&dir.join(name))
            .map_err(|why| format!("the bundle's {name} cannot be read: {why}"))?;
        if sha256_hex(&bytes) != expected {
            return Err(format!(
                "checksum mismatch for {name}; nothing was installed"
            ));
        }
    }
    let version = core_version(&dir.join(crate::shape::CORE))?;
    if !is_version(&version) {
        return Err(format!(
            "the bundle core reports a version that is not CalVer: {version}"
        ));
    }
    Ok(Bundle {
        dir: dir.to_path_buf(),
        version,
    })
}

/// Ask a VERIFIED core which version it is.
fn core_version(core: &Path) -> Result<String, String> {
    let out = run_core(core).map_err(|why| format!("the bundle core did not run: {why}"))?;
    if !out.status.success() {
        return Err("the bundle core did not report a version".to_owned());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or_default();
    first
        .split_whitespace()
        .next_back()
        .map(str::to_owned)
        .ok_or_else(|| "the bundle core printed no version line".to_owned())
}

/// A PRODUCT CROSSING of `clippy.toml`'s `Command` deny — the only one that is
/// neither tmux nor an `exec`.
///
/// Named, not numbered: an ordinal drifts the moment a door is added.
/// `tests/it/doors.rs` is the count of record, and it asks the compiler rather
/// than reading prose.
fn run_core(core: &Path) -> std::io::Result<std::process::Output> {
    #[allow(
        clippy::disallowed_types,
        reason = "the install's own version probe: a DIGEST-VERIFIED bundle core is asked which version it is, because the version directory is named for that answer"
    )]
    let mut command = std::process::Command::new(core);
    command.arg("--version").output()
}

// ─── the journal ─────────────────────────────────────────────────────────

/// The record a half-done publish is reversed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    /// The process that owns this install.
    pub pid: u32,
    /// The version being published.
    pub version: String,
    /// The ae home this record is for.
    pub home: PathBuf,
    /// The command link.
    pub link: PathBuf,
    /// Whether a command link existed before this install.
    pub link_had: bool,
    /// What it pointed at, when it did.
    pub link_old: String,
    /// Directories this install created, in creation order.
    pub created: Vec<PathBuf>,
}

impl Journal {
    /// The file's bytes, in the order [`Journal::parse`] accepts them.
    #[must_use]
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::new();
        let _ = writeln!(text, "format={JOURNAL_FORMAT}");
        let _ = writeln!(text, "pid={}", self.pid);
        let _ = writeln!(text, "version={}", self.version);
        let _ = writeln!(text, "home={}", self.home.display());
        let _ = writeln!(text, "link={}", self.link.display());
        let _ = writeln!(text, "link_had={}", u8::from(self.link_had));
        let _ = writeln!(text, "link_old={}", self.link_old);
        for path in &self.created {
            let _ = writeln!(text, "created_dir={}", path.display());
        }
        text
    }

    /// Parse a journal, holding it to the record THIS installer emits.
    ///
    /// # Errors
    ///
    /// One line naming the field that disagreed.
    pub fn parse(text: &str, paths: &Paths) -> Result<Self, String> {
        let mut format = "";
        let mut pid = "";
        let mut version = "";
        let mut home = "";
        let mut link = "";
        let mut link_had = "";
        let mut link_old = "";
        let mut created: Vec<PathBuf> = Vec::new();
        for line in text.lines() {
            if line.is_empty() {
                continue;
            }
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            match key {
                "format" => format = value,
                "pid" => pid = value,
                "version" => version = value,
                "home" => home = value,
                "link" => link = value,
                "link_had" => link_had = value,
                "link_old" => link_old = value,
                "created_dir" => created.push(PathBuf::from(value)),
                other => {
                    return Err(format!(
                        "install journal has an unknown field: {other} (a journal from another installer names retired fields)"
                    ));
                }
            }
        }
        if format != JOURNAL_FORMAT {
            return Err(format!(
                "install journal is format '{format}', this installer writes {JOURNAL_FORMAT}"
            ));
        }
        let pid: u32 = pid
            .parse()
            .map_err(|_| format!("install journal has an invalid pid: {pid}"))?;
        if !is_version(version) {
            return Err(format!("install journal version is invalid: {version}"));
        }
        if Path::new(home) != paths.home {
            return Err("install journal is malformed or for another home".to_owned());
        }
        let link = PathBuf::from(link);
        if link != paths.link {
            return Err("install journal is for another command path".to_owned());
        }
        validate_bin_destination(&link, &paths.home)?;
        let link_had = match link_had {
            "0" => false,
            "1" => true,
            other => return Err(format!("install journal has an invalid link_had: {other}")),
        };
        // The emitted set, exactly.
        let emitted = emitted_dirs(paths);
        for path in &created {
            path_components_ok(path, "install journal directory")?;
            if !emitted.contains(path) {
                return Err(format!(
                    "install journal directory path is not one of the emitted directories: {}",
                    path.display()
                ));
            }
        }
        Ok(Self {
            pid,
            version: version.to_owned(),
            home: paths.home.clone(),
            link,
            link_had,
            link_old: link_old.to_owned(),
            created,
        })
    }
}

/// Every directory a publish can create, and therefore the only ones a replay
/// may remove.
fn emitted_dirs(paths: &Paths) -> Vec<PathBuf> {
    let mut out = vec![paths.versions()];
    let mut cursor = paths.link.parent().map(Path::to_path_buf);
    // The command link's parent and its parent: `~/.local/bin` and `~/.local`.
    for _ in 0..2 {
        if let Some(path) = cursor {
            out.push(path.clone());
            cursor = path.parent().map(Path::to_path_buf);
        }
    }
    out
}

// ─── publication ─────────────────────────────────────────────────────────

/// What a publish did, for the caller that reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// The version directory now on disk.
    pub version_dir: PathBuf,
    /// The version published.
    pub version: String,
    /// What the session sweep and the version-directory sweep did, one line
    /// each, for the command that prints them. Empty on a first install: there
    /// are no sessions and no other version to prune.
    pub notes: Vec<String>,
}

/// The automatic publisher either committed the candidate or found that the
/// public pointer had caught up while the candidate was being prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomaticPublish {
    /// The candidate committed normally.
    Published(Published),
    /// The current public pointer was equal or newer under the install lock.
    Superseded {
        /// The candidate that was refused.
        candidate: String,
        /// The current public version that won the race.
        current: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishMode {
    Manual,
    NewerOnly,
}

/// Publish `bundle` under `paths`, atomically, and repoint the command link.
///
/// # Errors
///
/// One line naming what failed. On a failure whose rollback also failed, the
/// journal is PRESERVED and the message says so — the journal is the
/// retryability, so removing it is the irreversible step.
pub fn publish(bundle: &Bundle, paths: &Paths) -> Result<Published, String> {
    match publish_with_mode(bundle, paths, PublishMode::Manual)? {
        AutomaticPublish::Published(published) => Ok(published),
        AutomaticPublish::Superseded { .. } => {
            Err("manual publication unexpectedly used the automatic version guard".to_owned())
        }
    }
}

/// Publish an automatic candidate only when it is still strictly newer than
/// the public pointer at the final serialized decision point.
///
/// # Errors
///
/// The same publication failures as [`publish`], plus a malformed public
/// pointer that cannot safely be compared.
pub fn publish_newer(bundle: &Bundle, paths: &Paths) -> Result<AutomaticPublish, String> {
    publish_with_mode(bundle, paths, PublishMode::NewerOnly)
}

fn publish_with_mode(
    bundle: &Bundle,
    paths: &Paths,
    mode: PublishMode,
) -> Result<AutomaticPublish, String> {
    prepare_home(paths)?;
    // ONE PUBLISHER AT A TIME, from here until after the version sweep. Held
    // across the commit, not released by it — see [`LOCK`].
    let _held = crate::store::lock(&paths.lock(), LOCK_WAIT).map_err(|why| {
        format!(
            "another ae install or upgrade is in progress ({}): {why}",
            paths.lock().display()
        )
    })?;
    recover_existing(paths)?;

    // THE LATE AUTOMATIC GUARD. Discovery and archive verification happen
    // outside this lock. A manual publisher can therefore move the public
    // pointer while an automatic candidate downloads. Re-read it here, under
    // the install lock and before this attempt creates its journal or changes
    // a version/session/link, so the stale candidate becomes a clean no-op.
    if mode == PublishMode::NewerOnly {
        let current = current_public_version(paths)?;
        if compare_versions(&bundle.version, &current) != Some(std::cmp::Ordering::Greater) {
            return Ok(AutomaticPublish::Superseded {
                candidate: bundle.version.clone(),
                current,
            });
        }
    }

    // ONE census of every root, admitted BEFORE this attempt writes a journal
    // or touches a directory, a session or the command link: a meta that cannot
    // be read, or an orchestrator session this upgrade cannot relink, stops it
    // here, with nothing to roll back — and no replay to relink the old link.
    let plan = crate::migrate::plan_fleet(&paths.home)?;

    let (link_had, link_old) = current_link(&paths.link);
    let mut journal = Journal {
        pid: std::process::id(),
        version: bundle.version.clone(),
        home: paths.home.clone(),
        link: paths.link.clone(),
        link_had,
        link_old,
        created: Vec::new(),
    };
    let path = paths.journal();
    write_new(&path, &journal.render())
        .map_err(|why| format!("could not write install journal: {why}"))?;

    let fleet = |core: &Path, version: &str| crate::migrate::onto_fleet(plan, core, version);
    match publish_steps(bundle, paths, &mut journal, fleet) {
        Ok((mut published, hold)) => {
            // THE COMMIT. Everything above is reversible by [`replay`], and the
            // journal's `link_old` names the version directory it would relink
            // to. So the version sweep may not run until the journal is GONE:
            // a prune inside the transaction can delete its own rollback
            // target, and a later recovery would then relink the ae command to
            // a directory that is not there.
            std::fs::remove_file(&path).map_err(|why| {
                format!(
                    "install succeeded but the journal could not be removed; it is preserved at {}: {why}",
                    path.display()
                )
            })?;
            // STILL UNDER THE PUBLISHER LOCK: the journal is gone, so this
            // publish is committed and irreversible, but no other publisher may
            // move the command link while the sweep decides what nothing points
            // at any more.
            published.notes.extend(crate::migrate::prune_fleet(
                &paths.home,
                &paths.link,
                &bundle.version,
                &hold,
            ));
            Ok(AutomaticPublish::Published(published))
        }
        Err(why) => {
            if let Err(unwound) = replay(&journal, &path) {
                return Err(format!(
                    "{why}\nae: rollback incomplete ({unwound}); journal preserved at {} — rerun the installer to recover.",
                    path.display()
                ));
            }
            Err(why)
        }
    }
}

/// The version named by the public command pointer.
pub(crate) fn current_public_version(paths: &Paths) -> Result<String, String> {
    let target = std::fs::read_link(&paths.link).map_err(|why| {
        format!(
            "cannot read the current ae command pointer {}: {why}",
            paths.link.display()
        )
    })?;
    let expected = paths.versions();
    let Some(version_dir) = target.parent() else {
        return Err(format!(
            "the current ae command pointer has no version directory: {}",
            target.display()
        ));
    };
    let Some(version) = version_dir.file_name().and_then(std::ffi::OsStr::to_str) else {
        return Err(format!(
            "the current ae command pointer has no readable version: {}",
            target.display()
        ));
    };
    if target.file_name() != Some(std::ffi::OsStr::new(crate::shape::CORE))
        || version_dir.parent() != Some(expected.as_path())
        || !is_version(version)
    {
        return Err(format!(
            "the current ae command pointer is not a published version: {}",
            target.display()
        ));
    }
    Ok(version.to_owned())
}

/// Everything between the journal's creation and its removal, answering what
/// the fleet sweep tells the commit about the named instance roots (which it
/// HELD, which it settled) beside the publication.
fn publish_steps<H>(
    bundle: &Bundle,
    paths: &Paths,
    journal: &mut Journal,
    fleet: impl FnOnce(&Path, &str) -> Result<(Vec<String>, H), String>,
) -> Result<(Published, H), String> {
    let versions = paths.versions();
    mkdir_recorded(&versions, journal, paths)?;
    let version_dir = versions.join(&bundle.version);
    publish_version_dir(bundle, &version_dir)?;

    // BEFORE the repoint, and after the new core is whole on disk: every
    // placeable session is stepped, re-pointed and re-linked onto it, and the
    // daemons of the running ones are restarted. An unplaceable running session
    // fails here while `~/.local/bin/ae` still names the core that built it; a
    // stopped one is reported and skipped untouched.
    let core = version_dir.join(crate::shape::CORE);
    // THEN every named instance root, which shares this store and this link.
    // The default root goes first so its refusal stays exactly what it was; a
    // named root in doubt or failing part-way is reported and HELD, never a
    // reason to leave the default on the old core — unless the hold strands an
    // orchestrator session, which stops the publish here, before the relink.
    let (notes, hold) = fleet(&core, &bundle.version)?;

    let parent = paths
        .link
        .parent()
        .ok_or_else(|| format!("ae command path has no parent: {}", paths.link.display()))?;
    mkdir_recorded(parent, journal, paths)?;
    validate_bin_destination(&paths.link, &paths.home)?;
    relink(&paths.link, &core)?;
    let published = Published {
        version_dir,
        version: bundle.version.clone(),
        notes,
    };
    Ok((published, hold))
}

/// Stage the three members, mode them, and rename the whole directory in.
fn publish_version_dir(bundle: &Bundle, version_dir: &Path) -> Result<(), String> {
    if door::lstat(version_dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!(
            "installed version directory is a symlink, refusing to write through it: {}",
            version_dir.display()
        ));
    }
    if door::present(version_dir) {
        for name in [
            crate::shape::CORE,
            crate::shape::INSTALLER,
            crate::shape::MANIFEST,
        ] {
            let meta = door::lstat(&version_dir.join(name))
                .map_err(|_| format!("version {} is installed without {name}", bundle.version))?;
            if !meta.file_type().is_file() {
                return Err(format!(
                    "the installed {name} is not a regular non-symlink file"
                ));
            }
            let installed = door::read(&version_dir.join(name))
                .map_err(|why| format!("the installed {name} cannot be read: {why}"))?;
            let incoming = door::read(&bundle.dir.join(name))
                .map_err(|why| format!("the bundle's {name} cannot be read: {why}"))?;
            if installed != incoming {
                return Err(format!(
                    "version {} is already installed with different bytes",
                    bundle.version
                ));
            }
        }
        // Re-assert the published modes: the directory is the only thing
        // standing between the installed core and a stray write, so it is
        // restated rather than assumed.
        apply_modes(version_dir)?;
        return Ok(());
    }

    let stage = version_dir.with_file_name(format!(".stage.{}", std::process::id()));
    let _ = remove_private_tree(&stage);
    std::fs::create_dir(&stage).map_err(|why| {
        format!(
            "could not stage the version directory at {}: {why}",
            stage.display()
        )
    })?;
    let staged = stage_members(bundle, &stage).and_then(|()| apply_member_modes(&stage));
    if let Err(why) = staged {
        let _ = remove_private_tree(&stage);
        return Err(why);
    }
    if let Err(why) = std::fs::rename(&stage, version_dir) {
        let _ = remove_private_tree(&stage);
        return Err(format!(
            "could not publish {}: {why}",
            version_dir.display()
        ));
    }
    seal_dir(version_dir)
}

/// Copy the three members into the stage.
fn stage_members(bundle: &Bundle, stage: &Path) -> Result<(), String> {
    for name in [
        crate::shape::CORE,
        crate::shape::INSTALLER,
        crate::shape::MANIFEST,
    ] {
        std::fs::copy(bundle.dir.join(name), stage.join(name))
            .map_err(|why| format!("could not stage {name}: {why}"))?;
    }
    Ok(())
}

/// The published modes, on a stage or on an already-installed directory.
fn apply_modes(dir: &Path) -> Result<(), String> {
    apply_member_modes(dir)?;
    seal_dir(dir)
}

/// The three members' modes, without touching the directory they sit in.
fn apply_member_modes(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    for (name, mode) in [
        (crate::shape::CORE, MEMBER_MODE),
        (crate::shape::INSTALLER, MEMBER_MODE),
        (crate::shape::MANIFEST, MANIFEST_MODE),
    ] {
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(mode))
            .map_err(|why| format!("could not set the published mode on {name}: {why}"))?;
    }
    Ok(())
}

/// The directory's own read-only mode: the LAST step of a publish, after the
/// rename. macOS refuses to rename a directory it may not write (measured on
/// the macos-15 lane: `rename` of a 0555 stage fails with EACCES even within
/// one parent), so the stage is renamed writable and sealed in place.
fn seal_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(MEMBER_MODE)).map_err(|why| {
        format!(
            "could not set the published mode on {}: {why}",
            dir.display()
        )
    })
}

/// Replace the command link atomically.
fn relink(link: &Path, target: &Path) -> Result<(), String> {
    let parent = link
        .parent()
        .ok_or_else(|| format!("ae command path has no parent: {}", link.display()))?;
    let temp = parent.join(format!(".ae.{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    std::os::unix::fs::symlink(target, &temp)
        .map_err(|why| format!("could not stage the command link: {why}"))?;
    std::fs::rename(&temp, link).map_err(|why| {
        let _ = std::fs::remove_file(&temp);
        format!(
            "could not publish the command link {}: {why}",
            link.display()
        )
    })
}

// ─── directories ─────────────────────────────────────────────────────────

/// Create `path` and every missing ancestor, refusing to create THROUGH a
/// symlink.
fn mkdir_all_plain(path: &Path) -> Result<(), String> {
    for missing in missing_chain(path)?.iter().rev() {
        match std::fs::create_dir(missing) {
            Ok(()) => {}
            // ANOTHER PROCESS GOT THERE FIRST. This runs BEFORE the publisher
            // lock — the lock file lives inside the home, so the home has to
            // exist to be locked — and two first installs racing would
            // otherwise turn "the directory you wanted is there" into a failed
            // publish. Existing IS the postcondition; the ordering that matters
            // is enforced by the lock, immediately below.
            Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(why) => {
                return Err(format!(
                    "could not create directory {}: {why}",
                    missing.display()
                ));
            }
        }
    }
    Ok(())
}

/// The same, recording each directory this process actually created.
fn mkdir_recorded(path: &Path, journal: &mut Journal, paths: &Paths) -> Result<(), String> {
    for missing in missing_chain(path)?.iter().rev() {
        std::fs::create_dir(missing)
            .map_err(|why| format!("could not create directory {}: {why}", missing.display()))?;
        journal.created.push(missing.clone());
        append_line(
            &paths.journal(),
            &format!("created_dir={}\n", missing.display()),
        )
        .map_err(|why| format!("could not record directory ownership: {why}"))?;
    }
    Ok(())
}

/// The missing directories between `path` and its nearest existing ancestor,
/// deepest first.
fn missing_chain(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut missing = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        match door::lstat(&cursor) {
            Ok(meta) if meta.file_type().is_dir() => return Ok(missing),
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "cannot create directory through a symlink: {}",
                    cursor.display()
                ));
            }
            Ok(_) => {
                return Err(format!(
                    "cannot create directory over a non-directory path: {}",
                    cursor.display()
                ));
            }
            Err(_) => {}
        }
        missing.push(cursor.clone());
        let Some(parent) = cursor.parent().map(Path::to_path_buf) else {
            return Err(format!(
                "cannot find a parent directory for: {}",
                path.display()
            ));
        };
        if parent == cursor {
            return Err(format!(
                "cannot find a parent directory for: {}",
                path.display()
            ));
        }
        cursor = parent;
    }
}

// ─── recovery ────────────────────────────────────────────────────────────

/// Replay a journal left behind by an earlier install, or refuse.
fn recover_existing(paths: &Paths) -> Result<(), String> {
    let path = paths.journal();
    let Ok(meta) = door::lstat(&path) else {
        return Ok(());
    };
    if !meta.file_type().is_file() {
        return Err(format!(
            "install journal is not a regular file: {}",
            path.display()
        ));
    }
    let text =
        door::read_text(&path).map_err(|why| format!("install journal cannot be read: {why}"))?;
    let journal = Journal::parse(&text, paths).map_err(|why| {
        format!(
            "{why}; journal preserved at {} for diagnosis",
            path.display()
        )
    })?;
    if owner_alive(journal.pid) {
        return Err(format!(
            "another install is in progress (pid {}, journal {}); if no install is running, remove that file and rerun",
            journal.pid,
            path.display()
        ));
    }
    replay(&journal, &path).map_err(|why| {
        format!(
            "{why}; journal preserved at {} — rerun the installer to recover",
            path.display()
        )
    })
}

/// Whether the process that wrote a journal is still there.
fn owner_alive(pid: u32) -> bool {
    crate::procs::snapshot().is_none_or(|table| table.iter().any(|proc| proc.pid == pid))
}

/// Undo what `journal` records, then remove it.
fn replay(journal: &Journal, path: &Path) -> Result<(), String> {
    if journal.link_had {
        relink(&journal.link, Path::new(&journal.link_old))?;
    } else if door::present(&journal.link) {
        if door::lstat(&journal.link).is_ok_and(|meta| meta.file_type().is_dir()) {
            return Err(format!(
                "rollback cannot restore the command link over a directory: {}",
                journal.link.display()
            ));
        }
        std::fs::remove_file(&journal.link)
            .map_err(|why| format!("rollback could not remove the command link: {why}"))?;
    }
    for created in journal.created.iter().rev() {
        // `remove_dir` never removes content, so its failure is not a failed
        // reversal: an absent directory is already undone, and a NON-EMPTY one
        // holds something this install did not put there — a retained version
        // directory, or an operator's own file. Both are the designed final
        // state.
        let _ = std::fs::remove_dir(created);
    }
    std::fs::remove_file(path).map_err(|why| format!("could not remove the journal: {why}"))
}

// ─── small filesystem helpers ────────────────────────────────────────────

/// The command link's current target, when it has one.
fn current_link(link: &Path) -> (bool, String) {
    if door::lstat(link).is_ok_and(|meta| meta.file_type().is_symlink()) {
        let target = std::fs::read_link(link).unwrap_or_default();
        return (true, target.to_string_lossy().into_owned());
    }
    (false, String::new())
}

/// Create a file that must not already exist, at 0600.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Append one whole line to the journal.
fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    file.sync_all()
}

/// Remove one of OUR OWN private trees, whose members may be 0555.
///
/// # Errors
///
/// The tree could not be removed even after its members were re-moded.
pub fn remove_private_tree(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    // A SYMLINK IS NEVER RE-MODED, here or below. `set_permissions` FOLLOWS
    // one, so chmodding a link changes the mode of whatever it points at —
    // measured: pruning a version whose member linked to an external 0600 file
    // left that file 0644, and a link to another installed core would have
    // stripped its published mode. Only a verified real member is chmodded; a
    // link is simply unlinked, which needs no mode on the link at all.
    if door::lstat(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return std::fs::remove_file(path);
    }
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: a transaction-private tree is enumerated to re-mode its members before removal — 0555 refuses the unlink otherwise"
    )]
    let entries = std::fs::read_dir(path);
    if let Ok(entries) = entries {
        for entry in entries.flatten() {
            let child = entry.path();
            let Ok(meta) = door::lstat(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                let _ = std::fs::remove_file(&child);
            } else if meta.file_type().is_dir() {
                remove_private_tree(&child)?;
            } else {
                let _ = std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o644));
            }
        }
    }
    std::fs::remove_dir_all(path)
}

// ─── the command ─────────────────────────────────────────────────────────

/// `ae _install --from <dir>` — verify a bundle and publish it.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn run(
    tail: &[String],
    out: &mut impl std::io::Write,
    err: &mut impl std::io::Write,
) -> crate::error::Result<u8> {
    let (dir, newer_only) = match tail {
        [flag, dir] if flag == "--from" => (dir, false),
        [flag, dir, mode] if flag == "--from" && mode == NEWER_ONLY => (dir, true),
        _ => {
            writeln!(err, "{USAGE}")?;
            err.flush()?;
            return Ok(crate::entry::EXIT_USAGE);
        }
    };
    let Some(home) = crate::doors::home() else {
        writeln!(err, "ae: HOME is not set, so there is nowhere to install.")?;
        err.flush()?;
        return Ok(crate::entry::EXIT_USAGE);
    };
    let result = if newer_only {
        install_from_newer(Path::new(dir), &home)
    } else {
        install_from(Path::new(dir), &home).map(AutomaticPublish::Published)
    };
    match result {
        Ok(AutomaticPublish::Published(published)) => {
            for note in &published.notes {
                writeln!(out, "ae: {note}")?;
            }
            writeln!(
                out,
                "ae: installed {} under {}",
                published.version,
                published.version_dir.display()
            )?;
            writeln!(
                out,
                "ae {} installed: ~/.local/bin/ae\nIf your shell cannot find ae, copy this line to your shell and its startup file:\nexport PATH=\"$HOME/.local/bin:$PATH\"\nNext: ae init",
                published.version
            )?;
            // A WARNING, never a refusal: the install has to land on a machine
            // below the floor, because `ae version` is how the operator sees
            // the problem and `ae upgrade` is how they leave it behind. On
            // stdout with the `ae: ` prefix so `upgrade` — which reads this
            // child's notes off stdout — relays it too.
            if let Some(advisory) = crate::tmux_floor::advisory(
                &crate::transport::observe_tmux_floor(&crate::inventory::ServerId::Ambient),
            ) {
                for line in advisory.lines() {
                    writeln!(out, "ae: {line}")?;
                }
            }
            out.flush()?;
            Ok(0)
        }
        Ok(AutomaticPublish::Superseded { candidate, current }) => {
            writeln!(
                out,
                "ae: automatic candidate {candidate} skipped; current ae is {current}"
            )?;
            out.flush()?;
            Ok(0)
        }
        Err(why) => {
            writeln!(err, "ae: {why}")?;
            err.flush()?;
            Ok(crate::entry::EXIT_FAILED)
        }
    }
}

/// Verify then publish — the one path `_install` and `upgrade` share.
///
/// # Errors
///
/// Whatever [`verify`] or [`publish`] refused, verbatim.
pub fn install_from(dir: &Path, home: &Path) -> Result<Published, String> {
    let paths = fixed_paths(home)?;
    let bundle = verify(dir)?;
    publish(&bundle, &paths)
}

/// Verify an automatic bundle, then apply the late strictly-newer guard.
///
/// # Errors
///
/// Whatever [`verify`] or [`publish_newer`] refused, verbatim.
pub fn install_from_newer(dir: &Path, home: &Path) -> Result<AutomaticPublish, String> {
    let paths = fixed_paths(home)?;
    let bundle = verify(dir)?;
    publish_newer(&bundle, &paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths {
            home: PathBuf::from("/u/me/.ae"),
            link: PathBuf::from("/u/me/.local/bin/ae"),
        }
    }

    #[test]
    fn the_fixed_paths_are_home_and_nothing_else() {
        let derived = fixed_paths(Path::new("/u/me")).expect("a plain home");
        assert_eq!(derived, paths());
        // One trailing slash is a spelling, not a different home.
        assert_eq!(fixed_paths(Path::new("/u/me/")).expect("trailing"), paths());
    }

    #[test]
    fn a_home_that_cannot_be_journalled_is_refused_before_anything_is_derived() {
        for hostile in ["relative/home", "/u/../etc", "/u//me", "/u/me\n/evil"] {
            assert!(
                fixed_paths(Path::new(hostile)).is_err(),
                "accepted a hostile HOME: {hostile}"
            );
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds a real directory; the boundary is on product code"
    )]
    fn a_directory_another_process_created_first_is_not_a_failed_publish() {
        // The home has to exist before the lock inside it can be taken, so
        // this one step runs UNSERIALISED. Two first installs racing must not
        // turn "the directory is there" into a refusal — existing is the
        // postcondition, and the lock immediately after is what orders the
        // rest.
        // `/tmp` is a SYMLINK on macOS and `missing_chain` refuses to create
        // through one, so the fixture starts at the real directory.
        let base = Path::new("/private/tmp");
        let base = if base.is_dir() {
            base
        } else {
            Path::new("/tmp")
        };
        let root = base.join(format!("ae-mkdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let deep = root.join("a").join("b");
        assert!(mkdir_all_plain(&deep).is_ok(), "a fresh chain");
        assert!(
            mkdir_all_plain(&deep).is_ok(),
            "the same chain, already there"
        );
        assert!(deep.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_command_path_inside_the_ae_home_is_refused() {
        let paths = paths();
        assert!(
            validate_bin_destination(Path::new("/u/me/.ae/bin/ae"), &paths.home).is_err(),
            "a destination inside the home would be published under the immutable tree"
        );
        assert!(validate_bin_destination(&paths.link, &paths.home).is_ok());
    }

    #[test]
    fn calver_is_three_numbers_and_nothing_else() {
        assert!(is_version("2026.9.1"));
        assert!(is_version("2026.12.10"));
        for bad in [
            "",
            "2026.9",
            "2026.9.1.2",
            "v2026.9.1",
            "2026.9.x",
            "2026..1",
        ] {
            assert!(!is_version(bad), "accepted {bad}");
        }
    }

    #[test]
    fn calver_order_is_numeric_and_cannot_overflow() {
        use std::cmp::Ordering;

        assert_eq!(
            compare_versions("2026.10.1", "2026.9.99"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("2026.09.001", "2026.9.1"),
            Some(Ordering::Equal)
        );
        assert_eq!(
            compare_versions("2026.9.1", "2027.1.1"),
            Some(Ordering::Less)
        );
        let huge = format!("2026.9.{}", "9".repeat(256));
        assert_eq!(
            compare_versions(&huge, "2026.9.999"),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_versions("bad", "2026.9.1"), None);
    }

    #[test]
    fn the_digest_is_the_spelling_both_checksum_tools_emit() {
        // The empty input's SHA-256, lowercase hex — the value `sha256sum` and
        // `shasum -a 256` both print, and the one `parse_manifest` accepts.
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn a_journal_round_trips_through_its_own_parser() {
        let paths = paths();
        let journal = Journal {
            pid: 4242,
            version: "2026.9.1".to_owned(),
            home: paths.home.clone(),
            link: paths.link.clone(),
            link_had: true,
            link_old: "/u/me/.ae/versions/2026.8.2/ae-core".to_owned(),
            created: vec![paths.versions()],
        };
        assert_eq!(
            Journal::parse(&journal.render(), &paths).expect("its own record"),
            journal
        );
    }

    #[test]
    fn a_journal_from_another_installer_is_refused_rather_than_half_replayed() {
        let paths = paths();
        let good = Journal {
            pid: 1,
            version: "2026.9.1".to_owned(),
            home: paths.home.clone(),
            link: paths.link.clone(),
            link_had: false,
            link_old: String::new(),
            created: Vec::new(),
        }
        .render();
        // A foreign field set, a foreign home, a foreign command
        // path, a bad version, a bad flag, and a directory row naming live
        // state — every one a refusal, none a partial replay.
        for hostile in [
            format!("{good}config=/u/me/.ae/config\n"),
            good.replace("format=3", "format=2"),
            good.replace("/u/me/.ae", "/u/you/.ae"),
            good.replace("link=/u/me/.local/bin/ae", "link=/u/me/.local/bin/ae-next"),
            good.replace("version=2026.9.1", "version=latest"),
            good.replace("link_had=0", "link_had=maybe"),
            format!("{good}created_dir=/u/me/.ae/sessions/live\n"),
        ] {
            assert!(
                Journal::parse(&hostile, &paths).is_err(),
                "accepted a hostile journal: {hostile}"
            );
        }
    }

    #[test]
    fn the_emitted_directories_are_the_only_ones_a_replay_may_remove() {
        let paths = paths();
        let emitted = emitted_dirs(&paths);
        assert!(emitted.contains(&PathBuf::from("/u/me/.ae/versions")));
        assert!(emitted.contains(&PathBuf::from("/u/me/.local/bin")));
        assert!(emitted.contains(&PathBuf::from("/u/me/.local")));
        assert!(
            !emitted.contains(&PathBuf::from("/u/me/.ae")),
            "the home is created untracked and must never be a reversal target"
        );
    }
}
