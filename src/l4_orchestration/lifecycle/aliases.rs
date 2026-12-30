//! Old filesystem helper addresses retained by live rename. An alias is only
//! a symlink to a direct sibling; public session lookup still refuses links.
//! Cooperating writers hold the relevant lifecycle locks. As with teardown,
//! pathname operations retain the same-UID substitution residual of std fs.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::teardown::{DirKind, classify_dir};

/// Only a typed launch, stop or short address gets a historical suggestion.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    Launch,
    Literal,
    Stop,
    Helper,
    Rename,
}

impl Request {
    fn command(self, name: &str) -> String {
        match self {
            Self::Launch | Self::Literal => format!("ae {name}"),
            Self::Stop => format!("ae stop {name}"),
            Self::Helper => format!("ae @{name}"),
            Self::Rename => format!("the spelling '{name}'"),
        }
    }
}

/// Compare the node reached by lookup with the spelling returned by the
/// directory. This also covers a link before any reader can follow it.
fn spelling(dir: &Path, name: &str) -> io::Result<Option<String>> {
    use std::os::unix::fs::{DirEntryExt as _, MetadataExt as _};
    let wanted = match crate::store::node_meta(dir) {
        Ok(meta) => meta,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(why),
    };
    let root = crate::inventory::Roots::home_of(dir).ok_or(io::ErrorKind::InvalidInput)?;
    let entries = super::session_entries(root)?.ok_or(io::ErrorKind::NotFound)?;
    let mut matched = None;
    for entry in entries {
        let entry = entry?;
        if entry.file_name() == name {
            return Ok(Some(name.to_owned()));
        }
        if entry.ino() == wanted.ino() {
            let other = crate::store::node_meta(&entry.path())?;
            if other.dev() == wanted.dev()
                && other.ino() == wanted.ino()
                && let Ok(actual) = entry.file_name().into_string()
                && super::name_is_valid(&actual)
            {
                if matched.is_some() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                matched = Some(actual);
            }
        }
    }
    matched
        .map(Some)
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Explain a literal refusal only. No caller receives a replacement route.
pub(crate) fn refusal(root: &Path, name: &str, request: Request) -> Option<String> {
    let dir = super::sessions_dir(root).join(name);
    let present = match spelling(&dir, name) {
        Err(_) => return Some(format!("Error: cannot verify the spelling of '{name}'.")),
        Ok(Some(found)) if found != name => {
            if request == Request::Stop
                && matches!(classify_dir(&dir), DirKind::RealDir)
                && super::live_twin(&dir, name)
            {
                return None;
            }
            let hint = request.command(&found);
            return Some(format!("Error: '{name}' reaches '{found}'. Use {hint}."));
        }
        Ok(found) => found.is_some(),
    };
    if matches!(request, Request::Literal | Request::Rename) {
        return None;
    }
    let now = if present {
        if !matches!(classify_dir(&dir), DirKind::Symlink) {
            return None;
        }
        live_successor(&dir, name)?
    } else {
        let id = crate::rename::completed_identity(root, name)?;
        let names = super::sessions_with_id(root, &id).ok()?;
        let [current] = names.as_slice() else {
            return None;
        };
        let path = super::sessions_dir(root).join(current);
        (identity(&path, current)? == id).then(|| current.clone())?
    };
    let hint = request.command(&now);
    let create = if request == Request::Launch {
        format!(" To create another session, use ae {name} --local.")
    } else {
        String::new()
    };
    Some(format!(
        "Error: a session named '{name}' was renamed; that session is now '{now}'. Use {hint}.{create}"
    ))
}

/// A name from history must still belong to exactly one direct, real session.
fn identity(dir: &Path, name: &str) -> Option<String> {
    if !super::name_is_valid(name)
        || spelling(dir, name).ok()?? != name
        || !matches!(classify_dir(dir), DirKind::RealDir)
    {
        return None;
    }
    let bytes = plain_bytes(dir, crate::store::META)?;
    let id = crate::meta::session_id_of(&bytes);
    (crate::meta::sole_value(&bytes, "session")? == name.as_bytes()
        && super::session_life(dir, &id) == super::SessionLife::Live)
        .then_some(id)
}

/// The journal moves with its session, so a later rename can change both
/// the link and the current name. A supplied destination UUID must agree.
fn live_successor(dir: &Path, old: &str) -> Option<String> {
    let destination = resolve(dir)?;
    let new = destination.file_name()?.to_str()?;
    let id = identity(&destination, new)?;
    let prefix = format!("{old} -> ");
    let local = rows(&destination)?;
    let event = local.iter().rev().find(|row| {
        row.actor == crate::session_notice::RENAME_ACTOR
            && row.action == crate::session_notice::RENAME_ACTION
            && row
                .summary
                .as_deref()
                .is_some_and(|text| text.starts_with(&prefix))
    })?;
    let then = event.summary.as_deref()?.strip_prefix(&prefix)?;
    if !super::name_is_valid(then)
        || then == old
        || event.target_session_id.is_present() && event.target_session_id.value()? != id
    {
        return None;
    }
    Some(new.to_owned())
}

pub(super) fn plain_bytes(dir: &Path, file: &str) -> Option<Vec<u8>> {
    use crate::store::{BOUNDED_CAP, SourceRead, read_capped_in};
    let SourceRead::Ready(bytes) = read_capped_in(dir, file, BOUNDED_CAP).ok()? else {
        return None;
    };
    Some(bytes)
}

fn rows(dir: &Path) -> Option<Vec<crate::events::Event>> {
    let bytes = plain_bytes(dir, crate::store::EVENTS)?;
    if !bytes.ends_with(b"\n") {
        return None;
    }
    let log = crate::events::EventLog::parse_bytes(&bytes, crate::events::Cursor::default());
    log.skipped.is_empty().then_some(log.events)
}

/// Recognize without following: only a symlink naming a direct sibling can
/// be reclaimed. The target may be absent, so dangling aliases are reusable.
pub(crate) fn target(alias: &Path) -> Option<PathBuf> {
    checked_target(alias).ok().flatten()
}

fn checked_target(alias: &Path) -> io::Result<Option<PathBuf>> {
    match classify_dir(alias) {
        DirKind::Symlink => {}
        DirKind::StatErr(why) => return Err(why),
        _ => return Ok(None),
    }
    let sessions = alias.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let link = match fs::read_link(alias) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let target = sessions.join(link);
    let sibling = target.parent() == Some(sessions) && target.file_name().is_some();
    Ok((sibling && target != alias).then_some(target))
}

/// Resolve a helper directory once, to a real directory rather than a chain.
pub(crate) fn resolve(alias: &Path) -> Option<PathBuf> {
    target(alias).filter(|path| matches!(classify_dir(path), DirKind::RealDir))
}

/// Under the wanted name's lifecycle lock, reclaim only a recognized alias.
pub(crate) fn reclaim(alias: &Path) -> io::Result<()> {
    if target(alias).is_some() {
        fs::remove_file(alias)?;
    }
    Ok(())
}

/// Creation is exclusive: a raced file, directory or symlink stays untouched.
fn create_alias(alias: &Path, target: &Path) -> io::Result<()> {
    // A relative state root is already relative to the caller. From inside
    // sessions, only the sibling name avoids repeating that root in the link.
    let target = if target.is_absolute() {
        target
    } else {
        Path::new(
            target
                .file_name()
                .ok_or_else(|| io::Error::other("the alias target has no sibling name"))?,
        )
    };
    std::os::unix::fs::symlink(target, alias)?;
    if fs::read_link(alias)? != target {
        return Err(io::Error::other("the alias target did not verify"));
    }
    Ok(())
}

fn not_kept(alias: &Path, why: &io::Error, err: &mut impl Write) -> io::Result<()> {
    let alias = alias.to_string_lossy().escape_debug().to_string();
    let why = why.to_string().replace(['\r', '\n'], " ");
    writeln!(
        err,
        "Warning: old helper path {alias} was not kept ({why})."
    )
}

/// A failed alias never rolls back or fails the rename. Only reporting can fail.
fn keep_alias(alias: &Path, target: &Path, err: &mut impl Write) -> io::Result<()> {
    if let Err(why) = create_alias(alias, target) {
        not_kept(alias, &why, err)?;
    }
    Ok(())
}

fn entries(root: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut aliases = Vec::new();
    if let Some(entries) = super::session_entries(root)? {
        for entry in entries {
            let entry = entry?;
            let alias = entry.path();
            if !entry.file_name().to_string_lossy().starts_with('.')
                && let Some(target) = target(&alias)
            {
                aliases.push((alias, target));
            }
        }
    }
    Ok(aliases)
}

// The destination lifecycle lock already exists. Ask the same directory about
// alternate spellings without creating a lock or following a dangling link.
fn incoming(dir: &Path, prior: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    if dir == prior {
        return Ok(true);
    }
    let identity = |path: &Path| -> io::Result<(u64, u64, u64)> {
        let mut key = std::ffi::OsString::from(".lifecycle.");
        key.push(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        key.push(".lock");
        let meta = crate::store::node_meta(&path.with_file_name(key))?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((meta.dev(), meta.ino(), meta.nlink()))
    };
    let held = identity(dir)?;
    match identity(prior) {
        // A second hard link can counterfeit a folding lookup on a strict volume.
        Ok(other) if other == held && held.2 > 1 => Err(io::ErrorKind::InvalidData.into()),
        Ok(other) => Ok(other == held),
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(why) => Err(why),
    }
}

/// Under the name and publication locks, expire only paths into this vacancy.
pub(crate) fn expire(dir: &Path, warnings: &mut impl Write) -> io::Result<()> {
    if !matches!(classify_dir(dir), DirKind::Absent) && checked_target(dir)?.is_none() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let mut stale = Vec::new();
    for entry in crate::store::stream_entries(dir.parent().ok_or(io::ErrorKind::InvalidInput)?)? {
        let entry = entry?;
        let alias = entry.path();
        if !entry.file_name().to_string_lossy().starts_with('.')
            && let Some(prior) = checked_target(&alias)?
            && incoming(dir, &prior).map_err(|why| {
                let name = alias.to_string_lossy();
                let detail = format!("cannot compare helper path {name:?} ({why})");
                io::Error::new(why.kind(), detail)
            })?
        {
            stale.push((alias, prior));
        }
    }
    for (alias, prior) in stale {
        match checked_target(&alias)? {
            None if matches!(classify_dir(&alias), DirKind::Absent) => continue,
            Some(now) if now == prior => {}
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        match fs::remove_file(&alias) {
            Ok(()) => not_kept(&alias, &io::Error::other("name reused"), warnings)?,
            Err(why) if why.kind() == io::ErrorKind::NotFound => {}
            Err(why) => return Err(why),
        }
    }
    Ok(())
}

fn retarget_one(
    alias: &Path,
    prior: &Path,
    old_dir: &Path,
    new_dir: &Path,
    err: &mut impl Write,
) -> io::Result<()> {
    if prior == old_dir && target(alias).as_deref() == Some(old_dir) {
        match fs::remove_file(alias) {
            Ok(()) => keep_alias(alias, new_dir, err)?,
            Err(why) => not_kept(alias, &why, err)?,
        }
    }
    Ok(())
}

/// Retarget every prior alias directly, including after a stopped rename.
/// Never replace an entry that has ceased to be our alias.
pub(crate) fn retarget(root: &Path, old: &str, new: &str, err: &mut impl Write) -> io::Result<()> {
    let sessions = super::sessions_dir(root);
    let old_dir = sessions.join(old);
    let new_dir = sessions.join(new);
    let aliases = match entries(root) {
        Ok(aliases) => aliases,
        Err(why) => return not_kept(&old_dir, &why, err),
    };
    for (alias, prior) in aliases {
        retarget_one(&alias, &prior, &old_dir, &new_dir, err)?;
    }
    Ok(())
}

/// Keep the fresh source address only after checked publication.
pub(crate) fn keep_live(root: &Path, old: &str, new: &str, err: &mut impl Write) -> io::Result<()> {
    let sessions = super::sessions_dir(root);
    let new_dir = sessions.join(new);
    if matches!(classify_dir(&new_dir), DirKind::RealDir) {
        keep_alias(&sessions.join(old), &new_dir, err)?;
    }
    Ok(())
}

/// Remove dangling aliases. A target's lock prevents doctor from mistaking
/// the gap during rename for removal. Teardown already holds `removed`'s lock.
pub(crate) fn prune(root: &Path, removed: Option<&Path>) -> io::Result<()> {
    for (alias, prior) in entries(root)? {
        let _held = if removed == Some(prior.as_path()) {
            None
        } else {
            let Some(name) = prior.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let lock = super::sessions_dir(root).join(format!(".lifecycle.{name}.lock"));
            let Ok(held) = crate::store::lock(&lock, std::time::Duration::ZERO) else {
                continue;
            };
            Some(held)
        };
        if matches!(classify_dir(&prior), DirKind::Absent)
            && target(&alias).as_ref() == Some(&prior)
        {
            fs::remove_file(alias)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/it/regsid_aliases_spec.rs"]
mod regsid_aliases_spec;

#[cfg(test)]
#[path = "../../../tests/it/regsid_maintenance_spec.rs"]
mod regsid_maintenance_spec;

#[cfg(test)]
#[path = "../../../tests/it/regsid_retarget_spec.rs"]
mod regsid_retarget_spec;
