//! `_archive-publish <dir> <push-outcome> <push-ref> <preserved> <workdir> <archived-at>`
//! — the archive publisher and its `.publishing.<uuid>` claim.
//!
//! Reached IN PROCESS by `lifecycle::end`'s archive step and by `compact`, and
//! still addressable as the `_archive-publish` entry; each caller reads back the
//! one line `run` prints — `target\tfiles\tbytes` — and reports "Archived …".
//! This module only PUBLISHES: plan, mint, purge and teardown belong to those
//! callers.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::request_states::request_states;
use super::store::{
    archive_root_of, claim_path, count_tree, exists, fsync_dir, make_claim, messages_fingerprint,
    mkdir_0700, read_dir, read_file, require_real_root, symlink_meta, validate_tree,
    write_file_0600,
};
use super::{
    GitFacts, Sources, Volatiles, canonical_uuid, event_facts, fingerprint, is_canonical_uuid,
    memo_rows, memo_topics, meta_get, or_dash, roster, roster_slots,
};
use crate::state::EXIT_FAILED;

/// The operation facts the caller hands the publisher — everything the core
/// does NOT derive itself.
pub(crate) struct Ops<'a> {
    pub(crate) reason: Reason,
    pub(crate) push_outcome: &'a str,
    pub(crate) push_ref: &'a str,
    pub(crate) preserved: &'a str,
    pub(crate) workdir: &'a str,
    pub(crate) archived_at: &'a str,
}

/// The operation that produced this immutable recovery point.
#[derive(Clone, Copy)]
pub(crate) enum Reason {
    End,
    Reboot,
}

impl Reason {
    const fn text(self) -> &'static str {
        match self {
            Self::End => "end",
            Self::Reboot => "reboot",
        }
    }
}

/// The source locks and the directory they protect, retained until drop.
pub(crate) struct SourceGuards {
    dir: PathBuf,
    _files: [fs::File; 3],
    _activities: Vec<fs::File>,
    pub(crate) removed_git: Option<GitFacts>,
}

impl SourceGuards {
    fn git(&self, meta: &[u8], ops: &Ops, strict: bool) -> GitFacts {
        if strict {
            self.removed_git.as_ref().map_or_else(
                || derive_git(meta, ops.push_outcome, ops.workdir.as_bytes()),
                |g| GitFacts {
                    base: g.base.clone(),
                    final_commit: g.final_commit.clone(),
                    range: g.range.clone(),
                    count: g.count.clone(),
                },
            )
        } else {
            derive_git(meta, ops.push_outcome, ops.workdir.as_bytes())
        }
    }
}

/// Acquire meta, memo and events in that order, naming any refused lock.
pub(crate) fn hold_sources(dir: &Path) -> Result<SourceGuards, String> {
    // Each lock is its file's own name plus `.lock`, spelled by the store, so
    // this cannot drift from the lock the writer takes.
    let store = crate::store::open(dir);
    let meta = hold(&dir.join(crate::meta::FILE))?;
    let memo = hold(&store.memo_path())?;
    let events = hold(&store.events_path())?;
    Ok(SourceGuards {
        dir: dir.to_owned(),
        _files: [meta, memo, events],
        _activities: Vec::new(),
        removed_git: None,
    })
}

/// End and reboot keep cooperating writers out through the final snapshot
/// comparison and canonical unregister. Activity holds precede source holds.
pub(crate) fn hold_retained_sources(dir: &Path) -> crate::error::Result<SourceGuards> {
    let mut activities = Vec::new();
    for name in [
        ".console-writer.lock",
        ".console-admission.lock",
        ".goal-setter.lock",
        ".console-draft-mutation.lock",
        "telegram-outbound.cursor.lock",
        "teams-outbound.cursor.lock",
    ] {
        let path = dir.join(name);
        activities.push(
            crate::store::lock(&path, std::time::Duration::ZERO).map_err(|why| {
                io::Error::other(format!(
                    "retention could not lock {}: {why}",
                    path.display()
                ))
            })?,
        );
    }
    Ok(SourceGuards {
        _activities: activities,
        ..hold_sources(dir).map_err(io::Error::other)?
    })
}

/// Hold `path`'s lock, or say which lock could not be taken.
fn hold(path: &Path) -> Result<fs::File, String> {
    let lock = crate::store::lock_path(path);
    crate::store::lock(&lock, crate::store::LOCK_WAIT).map_err(|why| {
        format!(
            "archive: could not lock {}: {why}",
            lock.file_name()
                .unwrap_or(lock.as_os_str())
                .to_string_lossy()
        )
    })
}

/// `_archive-publish` core entry.
pub(crate) fn run(
    dir: &Path,
    ops: &Ops,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    run_policy(dir, ops, false, None, out, err)
}

/// End and reboot request complete retention and exact unchanged reuse.
pub(crate) fn retained_snapshot(
    dir: &Path,
    ops: &Ops,
    held: &SourceGuards,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    run_policy(dir, ops, true, Some(held), out, err)
}

/// Read a complete strict End archive for a captured UUID, without source locks.
pub(crate) fn completed_end(dir: &Path, id: &str) -> Option<Vec<u8>> {
    if !is_canonical_uuid(id) {
        return None;
    }
    let root = archive_root_of(dir)?;
    require_real_root(&root, false).ok()?;
    let target = root.join(id);
    validate_tree(&target, id).ok()?;
    super::retained::validate(&target.join("retained")).ok()?;
    let bytes = read_file(&target.join(super::store::META)).ok()?;
    (meta_get(&bytes, "reason") == "end" && meta_get(&bytes, "source_session_id") == id)
        .then_some(bytes)
}

pub(crate) fn mismatch(dir: &Path, target: &Path, why: &str) -> String {
    format!(
        "archive {} cannot match live directory {}: {why}. NOTHING was deleted. Move the whole STOPPED live directory to a new private recovery directory outside {}, then restart under a fresh name.",
        target.display(),
        dir.display(),
        dir.parent().unwrap_or(dir).display()
    )
}

fn run_policy(
    dir: &Path,
    ops: &Ops,
    strict: bool,
    borrowed: Option<&SourceGuards>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    // The timestamp comes from the caller (std cannot format one without a time
    // dependency), and argv is not trusted for being the normal caller's: the
    // exact UTC shape is validated before it reaches an immutable archive.
    if !is_archived_at(ops.archived_at) {
        writeln!(
            err,
            "archive: archived-at '{}' is not an ISO-8601 UTC instant (YYYY-MM-DDTHH:MM:SSZ).",
            ops.archived_at
        )?;
        return Ok(EXIT_FAILED);
    }

    // The coherent snapshot: hold all three source locks, in the one fixed
    // global order, through every read below.
    let owned;
    let held = if let Some(held) = borrowed {
        held
    } else {
        owned = match hold_sources(dir) {
            Ok(handles) => handles,
            Err(diag) => {
                writeln!(err, "{diag}")?;
                return Ok(EXIT_FAILED);
            }
        };
        &owned
    };
    run_guarded(dir, ops, strict, held, out, err)
}

fn run_guarded(
    dir: &Path,
    ops: &Ops,
    strict: bool,
    held: &SourceGuards,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if held.dir != dir {
        writeln!(
            err,
            "archive: source guards belong to a different directory."
        )?;
        return Ok(EXIT_FAILED);
    }

    // Classified-source refusal, under the locks, BEFORE any read: an existing
    // non-regular core source (symlink, FIFO, directory) fails the whole
    // publish and is NEVER opened.
    for file in [crate::meta::FILE, crate::store::MEMO, crate::store::EVENTS] {
        if super::nonregular_existing(&dir.join(file)) {
            writeln!(err, "archive: a non-regular {file} cannot be archived.")?;
            return Ok(EXIT_FAILED);
        }
    }

    // The coherent read, now that every source is a confirmed regular file.
    let before = fingerprint(dir);
    let (meta_bytes, memo_bytes, event_bytes) = match read_sources(dir) {
        Ok(triple) => triple,
        Err(diags) => {
            for diag in diags {
                writeln!(err, "{diag}")?;
            }
            return Ok(EXIT_FAILED);
        }
    };
    let (name, aid, id_origin) = match source_identity(&meta_bytes) {
        Ok(identity) => identity,
        Err(diag) => {
            writeln!(err, "{diag}")?;
            return Ok(EXIT_FAILED);
        }
    };

    // A roster ae cannot parse is a FAILED archive, never a partial one — the same
    // refusal the digest and meta both make, computed once and shared.
    let roster = match roster(&meta_bytes) {
        Ok(pairs) => pairs,
        Err(line) => {
            writeln!(err, "{line}")?;
            writeln!(err, "archive: could not archive '{name}'.")?;
            return Ok(EXIT_FAILED);
        }
    };

    let mut vol = Volatiles {
        snapshot: "archived",
        archived_at: ops.archived_at.to_owned(),
        git: held.git(&meta_bytes, ops, strict),
        push_outcome: ops.push_outcome.to_owned(),
        push_ref: ops.push_ref.to_owned(),
        preserved: ops.preserved.to_owned(),
    };

    let Some(root) = archive_root_of(dir) else {
        writeln!(err, "archive: '{}' has no archive root.", dir.display())?;
        return Ok(EXIT_FAILED);
    };
    if let Err(line) = require_real_root(&root, true) {
        writeln!(err, "{line}")?;
        return Ok(EXIT_FAILED);
    }
    let target = root.join(&aid);
    let reuse = strict && exists(&target);
    // The seat proof an archive carries: the source's overlay row, recorded
    // only when the source meta proves the orchestrator seat of this state
    // root, so a reader can prove the seat as it proves a live meta.
    let mut seat = root
        .parent()
        .filter(|home| crate::meta::is_seat(&meta_bytes, home))
        .map(|_| meta_get(&meta_bytes, crate::config::LOCAL_CONFIG_KEY));
    if !strict && exists(&target) {
        writeln!(
            err,
            "archive: {} already exists — an archive is immutable and is never merged into.",
            target.display()
        )?;
        return Ok(EXIT_FAILED);
    }

    let inventory = match prepare_policy(strict, reuse, dir, &target, &aid, &mut vol, &mut seat) {
        Ok(tree) => tree,
        Err(why) => {
            let why = if reuse {
                mismatch(dir, &target, &why)
            } else {
                why
            };
            writeln!(err, "Error: {why}")?;
            return Ok(EXIT_FAILED);
        }
    };

    let facts = StagedFacts {
        meta_bytes: &meta_bytes,
        memo_bytes: &memo_bytes,
        event_bytes: &event_bytes,
        aid: &aid,
        id_origin: &id_origin,
        roster: &roster,
        vol: &vol,
        reason: ops.reason,
        inventory: inventory.as_ref(),
        reuse,
        seat: seat.as_deref(),
    };
    publish_under_claim(&root, &target, dir, &facts, &before, out, err)
}

fn source_identity(meta: &[u8]) -> Result<(String, String, String), String> {
    let name = meta_get(meta, "session");
    let name = if name.is_empty() {
        "?".to_owned()
    } else {
        name
    };
    let raw_id = meta_get(meta, "session_id");
    let aid = canonical_uuid(&raw_id);
    if aid.is_empty() {
        return Err(format!(
            "archive: session '{name}' has no UUID session_id ('{raw_id}') — it cannot be archived."
        ));
    }
    let origin = meta_get(meta, "session_id_origin");
    let origin = if origin.is_empty() {
        "session".to_owned()
    } else {
        origin
    };
    Ok((name, aid, origin))
}

fn prepare_policy(
    strict: bool,
    reuse: bool,
    dir: &Path,
    target: &Path,
    aid: &str,
    vol: &mut Volatiles,
    seat: &mut Option<String>,
) -> Result<Option<super::retained::Inventory>, String> {
    if !strict {
        return Ok(None);
    }
    if reuse {
        validate_tree(target, aid)?;
        super::retained::validate(&target.join("retained"))?;
        let archived =
            read_file(&target.join(super::store::META)).map_err(|why| why.to_string())?;
        // Only timestamp/operation facts are substitutions. Independently
        // derived git base/final/range above still have to match the archive.
        vol.archived_at = meta_get(&archived, "archived_at");
        vol.push_outcome = meta_get(&archived, "git_push_outcome");
        vol.push_ref = meta_get(&archived, "git_push_ref");
        vol.preserved = meta_get(&archived, "preserved_work_dir");
        // An archive published before the seat keys existed carries none:
        // the candidate repeats what the archive recorded, so an unchanged
        // session still matches it.
        *seat = (meta_get(&archived, "source_meta_agent") == "true")
            .then(|| meta_get(&archived, "source_local_config"));
    }
    super::retained::inventory(dir).map(Some)
}

/// Under our atomic claim, stage → validate → durably publish, then report the
/// `target\tfiles\tbytes` line the consumer reads.
fn publish_under_claim(
    root: &Path,
    target: &Path,
    dir: &Path,
    facts: &StagedFacts,
    before: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let claim = claim_path(root, facts.aid);
    if let Err(why) = make_claim(&claim) {
        writeln!(
            err,
            "archive: another publisher holds {} (or a previous run crashed holding it): {why}",
            claim.display()
        )?;
        writeln!(
            err,
            "  ae will not guess-clean it. Inspect it, then remove it by hand if it is stale."
        )?;
        return Ok(EXIT_FAILED);
    }
    // Make the claim entry durable, so a crash mid-staging leaves a standing
    // marker rather than vanishing — best effort; a lost claim costs the marker,
    // never data.
    let _ = fsync_dir(root);

    // Everything up to (not including) the rename is a PRE-rename failure: the
    // source is untouched and nothing is published, so remove our own claim.
    if let Err(diag) = stage_and_validate(&claim, target, dir, facts, before, err) {
        if let Err(why) = fs::remove_dir_all(&claim) {
            writeln!(
                err,
                "archive: additionally, ae could not remove its own claim {} ({why}); remove it by hand before retrying.",
                claim.display()
            )?;
        }
        if facts.reuse {
            writeln!(err, "Error: {}", mismatch(dir, target, &diag))?;
        } else {
            writeln!(err, "{diag}")?;
        }
        return Ok(EXIT_FAILED);
    }

    if facts.reuse {
        // The complete candidate matched the immutable archive. Remove only
        // our disposable candidate/claim, never rewrite the recovery point.
        fs::remove_dir_all(&claim)?;
        fsync_dir(root)?;
        let (files, bytes) = count_tree(target);
        writeln!(out, "{}\t{files}\t{bytes}", target.display())?;
        return Ok(0);
    }

    // The commit boundary.
    let payload = claim.join("payload");
    if let Err(why) = fs::rename(&payload, target) {
        if let Err(e) = fs::remove_dir_all(&claim) {
            writeln!(
                err,
                "archive: additionally, ae could not remove its own claim {} ({e}).",
                claim.display()
            )?;
        }
        writeln!(
            err,
            "archive: could not publish {}: {why}",
            target.display()
        )?;
        return Ok(EXIT_FAILED);
    }

    // Past the point of no return: the archive IS present at `target`.
    if let Err(why) = fsync_dir(root) {
        writeln!(
            err,
            "archive: {} was renamed into place but its durability could not be confirmed (fsync archive root: {why}).",
            target.display()
        )?;
        writeln!(
            err,
            "  The claim {} is RETAINED as a recovery marker; the session is STOPPED and nothing was deleted. Verify the archive, then remove the claim by hand.",
            claim.display()
        )?;
        return Ok(EXIT_FAILED);
    }

    // Durable.
    if let Err(why) = fs::remove_dir(&claim) {
        writeln!(
            err,
            "archive: published {}, but could not remove the completed claim {} ({why}); inspect it and remove it by hand before retrying.",
            target.display(),
            claim.display()
        )?;
        if facts.inventory.is_some() {
            return Ok(EXIT_FAILED);
        }
    } else if facts.inventory.is_some() {
        fsync_dir(root)?;
    } else {
        let _ = fsync_dir(root);
    }

    let (files, bytes) = count_tree(target);
    writeln!(out, "{}\t{files}\t{bytes}", target.display())?;
    Ok(0)
}

/// The already-read, already-validated facts staging needs, grouped so the
/// staging entry stays under clippy's argument limit.
struct StagedFacts<'a> {
    reason: Reason,
    meta_bytes: &'a [u8],
    memo_bytes: &'a [u8],
    event_bytes: &'a [u8],
    aid: &'a str,
    id_origin: &'a str,
    roster: &'a [(String, String)],
    vol: &'a Volatiles,
    inventory: Option<&'a super::retained::Inventory>,
    reuse: bool,
    /// The seat overlay the source meta proves, when it proves the seat.
    seat: Option<&'a str>,
}

/// Stage the payload under the held claim and validate it — up to but NOT
/// including the rename (the caller owns the commit boundary).
fn stage_and_validate(
    claim: &Path,
    target: &Path,
    dir: &Path,
    facts: &StagedFacts,
    before: &str,
    err: &mut impl Write,
) -> Result<(), String> {
    let payload = claim.join("payload");
    let messages_dst = payload.join("messages");
    mkdir_0700(&payload).map_err(|why| format!("archive: could not stage payload: {why}"))?;
    mkdir_0700(&messages_dst).map_err(|why| format!("archive: could not stage messages: {why}"))?;

    // meta and the two ledgers come from the coherent snapshot; the meta is the
    // composed archive meta, not the live one.
    let meta_out = compose_meta(facts);
    write_file_0600(&payload.join(super::store::META), meta_out.as_bytes())
        .map_err(|why| format!("archive: could not write meta: {why}"))?;
    write_file_0600(&payload.join(super::store::MEMO), facts.memo_bytes)
        .map_err(|why| format!("archive: could not write memo.tsv: {why}"))?;
    write_file_0600(&payload.join(super::store::EVENTS), facts.event_bytes)
        .map_err(|why| format!("archive: could not write events.jsonl: {why}"))?;
    let (record, notes) = super::harness::from_meta(facts.meta_bytes, facts.aid);
    for note in notes {
        let _ = writeln!(err, "archive: note: {note}");
    }
    write_file_0600(
        &payload.join(super::harness::FILE),
        &super::harness::encode(&record),
    )
    .map_err(|why| format!("archive: could not write harness.tsv: {why}"))?;

    // Messages: NEVER follow a symlinked or non-directory messages/ root.
    let messages_src = dir.join("messages");
    let messages_real = matches!(symlink_meta(&messages_src), Ok(m) if m.is_dir());
    if facts.inventory.is_none() && !messages_real && exists(&messages_src) {
        let _ = writeln!(
            err,
            "archive: skipping messages/ — it is a symlink or not a directory, and an archive never follows one."
        );
    }
    if let Some(tree) = facts.inventory {
        super::retained::stage(dir, &payload, tree)?;
    } else if messages_real {
        let before_msgs = messages_fingerprint(&messages_src);
        stage_messages(&messages_src, &messages_dst, err)?;
        if messages_fingerprint(&messages_src) != before_msgs {
            return Err(format!(
                "archive: session '{}' messages changed while publishing; retry.",
                meta_get(facts.meta_bytes, "session")
            ));
        }
    }

    // The digest is rendered against the STAGED messages, so a skipped body reads
    // 'Payload: unavailable' and no dangling messages/<base> link is ever named.
    let digest = super::render(
        &Sources {
            meta: facts.meta_bytes,
            memo: facts.memo_bytes,
            events: facts.event_bytes,
        },
        &messages_dst,
        facts.aid,
        &event_facts(facts.event_bytes),
        facts.roster,
        facts.vol,
    );
    write_file_0600(&payload.join("digest.md"), digest.as_bytes())
        .map_err(|why| format!("archive: could not write digest.md: {why}"))?;

    // Defence in depth: the locked sources must not have moved under us.
    if fingerprint(dir) != before {
        return Err(format!(
            "archive: session '{}' changed while publishing; retry.",
            meta_get(facts.meta_bytes, "session")
        ));
    }

    if let Some(tree) = facts.inventory {
        super::retained::reprove(dir, &payload, tree)?;
        let current = read_sources(dir).map_err(|why| why.join("; "))?;
        if current.0 != facts.meta_bytes
            || current.1 != facts.memo_bytes
            || current.2 != facts.event_bytes
        {
            return Err("archive: core bytes changed while publishing; retry.".to_owned());
        }
    }

    validate_tree(&payload, facts.aid)?;
    if facts.reuse && !super::retained::same_tree(&payload, target)? {
        return Err("complete archive snapshot differs; nothing was deleted".to_owned());
    }

    // TOCTOU: refuse if the target appeared while we staged.
    if !facts.reuse && exists(target) {
        return Err(format!(
            "archive: {} appeared while staging — refusing to overwrite it.",
            target.display()
        ));
    }

    // Durable staging: fsync the files' directories before the caller renames, so
    // the payload is wholly present after a crash, never a torn tree.
    fsync_dir(&messages_dst).map_err(|why| format!("archive: fsync messages: {why}"))?;
    fsync_dir(&payload).map_err(|why| format!("archive: fsync payload: {why}"))?;
    Ok(())
}

/// Compose the archive `meta` file — its key order and values, from the
/// coherent snapshot and the shared, already-validated facts.
fn compose_meta(facts: &StagedFacts) -> String {
    let meta = facts.meta_bytes;
    let g = |key: &str| meta_get(meta, key);
    let ev = event_facts(facts.event_bytes);
    let rows = memo_rows(facts.memo_bytes);
    let handover = rows.iter().filter(|r| r.topic == "handover").count();
    let topics = memo_topics(&rows).len();
    let pending = request_states(facts.event_bytes)
        .iter()
        .filter(|r| r.status == "pending")
        .count();

    let mut out = String::new();
    let _ = writeln!(out, "archive_version=1");
    let _ = writeln!(out, "archive_id={}", facts.aid);
    let _ = writeln!(out, "archive_id_origin={}", facts.id_origin);
    let _ = writeln!(out, "archived_at={}", facts.vol.archived_at);
    let _ = writeln!(out, "reason={}", facts.reason.text());
    let _ = writeln!(out, "source_session={}", g("session"));
    let _ = writeln!(out, "source_work_dir={}", or_dash(&g("work_dir")));
    let source_id = if facts.id_origin == "session" {
        g("session_id")
    } else {
        "-".to_owned()
    };
    let _ = writeln!(out, "source_session_id={source_id}");
    let _ = writeln!(out, "source_mode={}", g("mode"));
    let _ = writeln!(out, "source_origin={}", g("origin"));
    let _ = writeln!(out, "source_layout={}", g("layout"));
    let _ = writeln!(out, "source_ae_version={}", or_dash(&g("ae_version")));
    let _ = writeln!(out, "source_goal={}", g("goal"));
    let _ = writeln!(
        out,
        "parent_archive_id={}",
        or_dash(&g("parent_archive_id"))
    );
    let _ = writeln!(out, "git_base_commit={}", facts.vol.git.base);
    let _ = writeln!(out, "git_final_commit={}", facts.vol.git.final_commit);
    let _ = writeln!(out, "git_commit_range={}", facts.vol.git.range);
    let _ = writeln!(out, "git_commit_count={}", facts.vol.git.count);
    let _ = writeln!(out, "git_push_outcome={}", facts.vol.push_outcome);
    let _ = writeln!(out, "git_push_ref={}", facts.vol.push_ref);
    let _ = writeln!(out, "preserved_work_dir={}", facts.vol.preserved);
    let _ = writeln!(out, "event_count={}", ev.count);
    let _ = writeln!(out, "event_first_at={}", or_dash(&ev.first));
    let _ = writeln!(out, "event_last_at={}", or_dash(&ev.last));
    let _ = writeln!(out, "handover_count={handover}");
    let _ = writeln!(out, "memo_topic_count={topics}");
    let _ = writeln!(out, "pending_request_count={pending}");
    if let Some(overlay) = facts.seat {
        let _ = writeln!(out, "source_meta_agent=true");
        let _ = writeln!(out, "source_local_config={overlay}");
    }
    // The roster is already parsed and stripped to alias:name; agents first, then
    // the per-slot binaries, in two passes.
    for (slot, refname) in facts.roster {
        let _ = writeln!(out, "agent.{slot}={refname}");
    }
    for slot in roster_slots(meta) {
        let bin = meta_get(meta, &format!("agent_bin.{slot}"));
        if !bin.is_empty() {
            let _ = writeln!(out, "agent_bin.{slot}={bin}");
        }
    }
    out
}

/// `_ar_git_head`/`_ar_git_range` as `_end_archive_step` drives them for a
/// PUBLISH: nothing when the run is not git-managed; otherwise the base
/// recorded at launch and the passed work dir's HEAD and range.
fn derive_git(meta_bytes: &[u8], push_outcome: &str, workdir: &[u8]) -> GitFacts {
    if push_outcome == "not-managed" {
        return GitFacts {
            base: "-".to_owned(),
            final_commit: "-".to_owned(),
            range: "-".to_owned(),
            count: "-".to_owned(),
        };
    }
    let base = {
        let b = meta_get(meta_bytes, "git_base_commit");
        if b.is_empty() { "-".to_owned() } else { b }
    };
    let final_commit = crate::git::head(workdir);
    let (range, count) = crate::git::range(workdir, &base, &final_commit);
    GitFacts {
        base,
        final_commit,
        range,
        count,
    }
}

/// Whether `s` is EXACTLY the archive instant `YYYY-MM-DDTHH:MM:SSZ`: 20
/// ASCII bytes, digits in the field positions, the fixed separators, and cheap
/// in-range field values (a control byte, a newline, or a wrong width is
/// refused).
fn is_archived_at(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        let ok = match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'Z',
            _ => c.is_ascii_digit(),
        };
        if !ok {
            return false;
        }
    }
    let field = |from: usize, to: usize| -> u32 {
        s[from..to]
            .bytes()
            .fold(0, |acc, c| acc * 10 + u32::from(c - b'0'))
    };
    let (month, day) = (field(5, 7), field(8, 10));
    let (hour, min, sec) = (field(11, 13), field(14, 16), field(17, 19));
    (1..=12).contains(&month) && (1..=31).contains(&day) && hour <= 23 && min <= 59 && sec <= 60
}

/// `meta`'s value for `key` read directly from a path (only used before the
/// coherent snapshot exists, for the session name in a refusal message).
fn read_source(path: &Path) -> Result<Vec<u8>, String> {
    match read_file(path) {
        Ok(bytes) => Ok(bytes),
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(why) => Err(format!(
            "archive: cannot read {} — refusing to publish an archive with its evidence dropped: {why}",
            path.display()
        )),
    }
}

/// The three core source blobs — meta, memo.tsv, events.jsonl — from the
/// coherent snapshot.
type CoreBytes = (Vec<u8>, Vec<u8>, Vec<u8>);

/// Read the three core sources from the coherent snapshot.
fn read_sources(dir: &Path) -> Result<CoreBytes, Vec<String>> {
    let store = crate::store::open(dir);
    match (
        read_source(&dir.join(crate::meta::FILE)),
        read_source(&store.memo_path()),
        read_source(&store.events_path()),
    ) {
        (Ok(m), Ok(mo), Ok(e)) => Ok((m, mo, e)),
        (m, mo, e) => Err([m, mo, e].into_iter().filter_map(Result::err).collect()),
    }
}

/// Copy the DIRECT, regular, non-symlink `messages/*.txt` into `dst` at `0600`.
fn stage_messages(src: &Path, dst: &Path, err: &mut impl Write) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = match read_dir(src) {
        Ok(paths) => paths,
        // The caller reaches here only for a REAL directory.
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(why) => {
            return Err(format!(
                "archive: cannot enumerate messages/ ({why}) — refusing rather than publish an archive that may be missing message bodies."
            ));
        }
    };
    entries.sort();
    for path in entries {
        if path.extension().is_none_or(|e| e != "txt") {
            continue;
        }
        let base = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(meta) = symlink_meta(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let _ = writeln!(
                err,
                "archive: skipping messages/{base} — it is a symlink, and an archive never follows one."
            );
            continue;
        }
        if !meta.is_file() {
            let _ = writeln!(
                err,
                "archive: skipping messages/{base} — not a regular file."
            );
            continue;
        }
        let bytes = read_file(&path).map_err(|_| {
            format!(
                "archive: cannot read messages/{base} — refusing to publish an archive missing a payload it references."
            )
        })?;
        write_file_0600(&dst.join(&base), &bytes)
            .map_err(|why| format!("archive: could not stage messages/{base}: {why}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod equivalence_tests {
    use super::{Ops, Reason, hold_retained_sources, retained_snapshot, validate_tree};
    use std::path::{Path, PathBuf};

    const AID: &str = "33333333-3333-3333-3333-333333333333";
    const AT: &str = "2026-08-01T00:00:00Z";

    struct Home(PathBuf);
    impl Home {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-equiv-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("home");
            Self(dir)
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A publishable session under `<home>/sessions/sess` with one memo, one event, one
    /// message body.
    fn session(home: &Path) -> PathBuf {
        let dir = home.join("sessions").join("sess");
        std::fs::create_dir_all(dir.join("messages")).unwrap();
        std::fs::create_dir_all(home.join("archive")).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!("session=sess\nsession_id={AID}\nsession_id_origin=session\nmode=local\norigin=/o\nagent.main=cl:lead:sid\n"),
        )
        .unwrap();
        std::fs::write(dir.join("memo.tsv"), "ts1\tcl:lead\thandover\tpicking up\n").unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"ts\":\"2026-08-01T00:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"ask\"}\n",
        )
        .unwrap();
        std::fs::write(dir.join("messages").join("m1.txt"), "hello\n").unwrap();
        dir
    }

    fn publish(dir: &Path) -> u8 {
        let ops = Ops {
            reason: Reason::End,
            push_outcome: "-",
            push_ref: "-",
            preserved: "-",
            workdir: "-",
            archived_at: AT,
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let held = hold_retained_sources(dir).expect("writer holds");
        let code = retained_snapshot(dir, &ops, &held, &mut out, &mut err).expect("publish ran");
        assert_eq!(code, 0, "publish: {}", String::from_utf8_lossy(&err));
        code
    }

    /// Exercise the strict candidate comparison used by both destructive
    /// callers; the legacy subset comparator no longer exists.
    fn live_matches_existing_archive(
        dir: &Path,
        archive: &Path,
        aid: &str,
    ) -> Result<bool, String> {
        validate_tree(archive, aid)?;
        let held = hold_retained_sources(dir).map_err(|why| why.to_string())?;
        let ops = Ops {
            reason: Reason::End,
            push_outcome: "-",
            push_ref: "-",
            preserved: "-",
            workdir: "-",
            archived_at: AT,
        };
        retained_snapshot(dir, &ops, &held, &mut std::io::sink(), &mut std::io::sink())
            .map(|code| code == 0)
            .map_err(|why| why.to_string())
    }

    #[test]
    fn an_unchanged_session_matches_its_archive() {
        let home = Home::new("match");
        let dir = session(&home.0);
        publish(&dir);
        let archive = home.0.join("archive").join(AID);
        assert_eq!(
            live_matches_existing_archive(&dir, &archive, AID),
            Ok(true),
            "an unmodified session equals its own archive"
        );
    }

    #[test]
    fn an_appended_memo_is_drift() {
        let home = Home::new("memo");
        let dir = session(&home.0);
        publish(&dir);
        let archive = home.0.join("archive").join(AID);
        // The live session ran on and wrote another memo row after the archive.
        std::fs::write(
            dir.join("memo.tsv"),
            "ts1\tcl:lead\thandover\tpicking up\nts2\tcl:lead\thandover\tmore\n",
        )
        .unwrap();
        assert_eq!(
            live_matches_existing_archive(&dir, &archive, AID),
            Ok(false)
        );
    }

    #[test]
    fn an_appended_event_is_drift() {
        let home = Home::new("events");
        let dir = session(&home.0);
        publish(&dir);
        let archive = home.0.join("archive").join(AID);
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"ts\":\"2026-08-01T00:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"ask\"}\n{\"ts\":\"2026-08-02T00:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"reply\"}\n",
        )
        .unwrap();
        assert_eq!(
            live_matches_existing_archive(&dir, &archive, AID),
            Ok(false)
        );
    }

    #[test]
    fn a_new_message_body_is_drift() {
        let home = Home::new("msg");
        let dir = session(&home.0);
        publish(&dir);
        let archive = home.0.join("archive").join(AID);
        std::fs::write(dir.join("messages").join("m2.txt"), "second\n").unwrap();
        assert_eq!(
            live_matches_existing_archive(&dir, &archive, AID),
            Ok(false)
        );
    }

    #[test]
    fn a_changed_message_body_is_drift() {
        let home = Home::new("msgedit");
        let dir = session(&home.0);
        publish(&dir);
        let archive = home.0.join("archive").join(AID);
        std::fs::write(dir.join("messages").join("m1.txt"), "HELLO\n").unwrap();
        assert_eq!(
            live_matches_existing_archive(&dir, &archive, AID),
            Ok(false)
        );
    }

    #[test]
    fn a_non_archive_tree_is_an_error_not_a_match() {
        let home = Home::new("badtree");
        let dir = session(&home.0);
        // No publish — point at an empty dir that is not a valid archive.
        let not_archive = home.0.join("archive").join(AID);
        std::fs::create_dir_all(&not_archive).unwrap();
        assert!(
            live_matches_existing_archive(&dir, &not_archive, AID).is_err(),
            "an invalid archive tree refuses, never silently matches"
        );
    }
}
