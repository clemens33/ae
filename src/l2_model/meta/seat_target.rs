//! The door-checked seat target: a recorded or spelled seat directory proved
//! through `crate::doors` before it is recorded or used, the refusal wording
//! for those proofs, and the pure pre-lock gate in front of them.

use std::path::{Path, PathBuf};

use super::{
    Anomaly, Meta, SEAT_WORK_DIR_EMPTY, SEAT_WORK_DIR_NON_UTF8, SeatProvenance, SeatTarget,
    checked_seat_work_dir, contained_in, explicit_seat_row, resolve_seat_target,
    seat_work_dir_refusal,
};

/// Validate an EXPLICIT seat target for recording: local mode, no legacy
/// `agent.<slot>` rows, strict directory proof, control-root containment.
/// Returns the canonical row value to store. Refuses before any write —
/// callers publish only on `Ok`, so a refusal leaves the meta byte-identical.
///
/// A relative dir joins the invoker cwd (the namer, not the session) and is
/// then proven like any other spelling. Containment binds explicit targets
/// only: inherited session dirs were proven by their own launch.
///
/// # Errors
///
/// The refusal naming the defect: non-local mode, legacy roster rows, an
/// unprovable target, or a target at-or-under ae state or the origin `.ae`.
pub fn record_seat_target(
    meta: &Meta,
    slot: &str,
    dir: &str,
    state_root: &Path,
    invoker_cwd: &Path,
) -> Result<String, String> {
    match meta.mode() {
        Some("local") => {}
        Some(mode) => {
            return Err(format!(
                "explicit seat targets record on local sessions only — this session's mode is '{mode}'."
            ));
        }
        None => {
            return Err(
                "explicit seat targets record on local sessions only — this session records no mode."
                    .to_owned(),
            );
        }
    }
    if meta
        .anomalies()
        .iter()
        .any(|anomaly| matches!(anomaly, Anomaly::LegacyRoster { .. }))
    {
        return Err(
            "a legacy agent.<slot> row is recorded — seat targets need a v2 roster; start a fresh session."
                .to_owned(),
        );
    }
    // Empty input refuses before the join and every door read: joining it
    // would silently accept the caller cwd as a target nobody named.
    if dir.is_empty() {
        return Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_EMPTY));
    }
    let spelled = PathBuf::from(dir);
    let joined = if spelled.is_absolute() {
        spelled
    } else {
        invoker_cwd.join(spelled)
    };
    let canonical = crate::doors::canonical_strict_dir(&joined)
        .map_err(|error| strict_refusal(dir, &error, "restore it or choose another target"))?;
    let canonical_root = crate::doors::canonical_strict_dir(state_root).map_err(|error| {
        strict_refusal(
            &state_root.display().to_string(),
            &error,
            "ae state itself is unreadable",
        )
    })?;
    if contained_in(&canonical, &canonical_root) {
        return Err(format!(
            "the target '{}' is at-or-under the ae state root '{}' — worker targets must live outside ae state.",
            canonical.display(),
            canonical_root.display()
        ));
    }
    if let Some(origin) = meta.origin().filter(|origin| !origin.is_empty()) {
        let ae = Path::new(origin).join(crate::inventory::WORKTREE_STATE_DIR);
        if let Some(ae_root) = crate::doors::canonical_optional_ae(&ae).map_err(|error| {
            strict_refusal(
                &ae.display().to_string(),
                &error,
                "the origin .ae dir is present but unusable",
            )
        })? && contained_in(&canonical, &ae_root)
        {
            return Err(format!(
                "the target '{}' is at-or-under the origin .ae dir '{}' — worker targets must live outside ae state.",
                canonical.display(),
                ae_root.display()
            ));
        }
    }
    canonical_row_value(slot, &canonical)
}

/// The row value for a proven canonical destination: UTF-8 text or refusal.
/// Pure over the path — the record helper proves the place first, this
/// proves the spelling is row-safe. A non-UTF8 destination refuses with the
/// shared detail rather than letting `display()` lossily rewrite it into a
/// DIFFERENT persisted path.
pub(super) fn canonical_row_value(slot: &str, canonical: &Path) -> Result<String, String> {
    match canonical.to_str() {
        Some(text) => checked_seat_work_dir(slot, text),
        None => Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_NON_UTF8)),
    }
}

/// Re-prove a recorded target immediately before use: re-canonicalize the
/// STORED path and require equality — a retargeted alias or a swapped node
/// refuses with the shared row wording instead of following into a surprise
/// destination.
///
/// # Errors
///
/// The shared `work_dir.<slot>` refusal when the target moved, vanished, or
/// stopped being a directory.
pub fn check_seat_target_use(slot: &str, target: &SeatTarget) -> Result<(), String> {
    let proven = crate::doors::canonical_strict_dir(&target.canonical).map_err(|error| {
        let detail = match error {
            crate::doors::StrictDirError::Absent { .. } => "recorded target gone",
            crate::doors::StrictDirError::Unreadable { .. } => "recorded target unreadable",
            crate::doors::StrictDirError::NotDirectory { .. } => {
                "recorded target is no longer a directory"
            }
        };
        seat_work_dir_refusal(slot, detail)
    })?;
    if proven == target.canonical {
        Ok(())
    } else {
        Err(seat_work_dir_refusal(
            slot,
            "recorded target destination changed",
        ))
    }
}

/// The directory a spawn's pane starts in: the seat's checked target when its
/// row resolves, else the session spelling verbatim. Both provenances take
/// the same equality invariant — the ACTUAL RETURNED SPELLING is
/// strict-checked immediately before return against the held canonical —
/// but failure is provenance-correct: explicit rows refuse with the shared
/// row wording, while an inherited session dir names itself as gone,
/// unreadable, not-a-directory, or moved, with a restore-the-session-dir
/// remedy (no row, no retire). Typed helper, exercised by tests; consumer
/// wiring lands with the B2 cutover.
///
/// # Errors
///
/// The shared `work_dir.<slot>` refusal for explicit rows; the inherited
/// session-dir refusal for inherited ones; the unknown-seat refusal when
/// the slot names no recorded seat at all.
pub fn checked_pane_start_dir(
    meta: &Meta,
    slot: &str,
    session_dir: &str,
    session_canonical: PathBuf,
) -> Result<String, String> {
    let target = resolve_seat_target(meta, slot, session_canonical)?;
    match target.provenance {
        SeatProvenance::Explicit => {
            check_seat_target_use(slot, &target)?;
            Ok(target.canonical.display().to_string())
        }
        // Inherited takes the same equality invariant, but the failure is
        // provenance-correct: no row is recorded, so the refusal names the
        // session directory and its remedy — never "present", never
        // "recorded target", never "retire the seat".
        SeatProvenance::Inherited => {
            // Strict-check the ACTUAL RETURNED SPELLING, not just the held
            // canonical: an alias retargeted after the baseline would pass a
            // held-canonical check while the spelling resolves elsewhere.
            let proven = crate::doors::canonical_strict_dir(Path::new(session_dir))
                .map_err(|error| inherited_dir_refusal(session_dir, &error))?;
            if proven == target.canonical {
                Ok(session_dir.to_owned())
            } else {
                Err(format!(
                    "the session directory '{session_dir}' no longer resolves to its recorded place — restore it before resuming this seat."
                ))
            }
        }
    }
}

/// The ONLY pre-lock check a spawn target gets: REPRESENTABILITY, not
/// semantics. A non-UTF8 spelling can never become a row value, and a
/// missing state root can never prove containment — both are unexpressible
/// in [`record_seat_target`]'s `(&str, &Path)` signature, so this gate runs
/// before the session check (fail fast) AND first inside the locked core
/// (authoritative), and it cannot reorder any record refusal. Everything
/// semantic — empty, control, strict proof, containment, mode, legacy —
/// lives only in the locked core. Pure: no door read, no meta read.
///
/// # Errors
///
/// The direct refusal when a `Some` spelling is not UTF-8 or no state root
/// is available. `None` always plans to no explicit target.
pub fn plan_spawn_target(
    target: Option<&Path>,
    state_root: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let Some(spelled) = target else {
        return Ok(None);
    };
    #[allow(
        clippy::unnecessary_debug_formatting,
        reason = "Debug escapes non-UTF8 bytes losslessly; Display would print lossy replacement chars for the very bytes refused"
    )]
    if spelled.to_str().is_none() {
        return Err(format!(
            "the spelled target {spelled:?} is not UTF-8 — explicit seat targets must be UTF-8."
        ));
    }
    if state_root.is_none() {
        return Err(
            "no ae state root is available — an explicit target cannot prove containment."
                .to_owned(),
        );
    }
    Ok(Some(spelled.to_path_buf()))
}

/// The directory an EXPLICIT seat's pane starts in: the recorded row,
/// re-proven immediately before use. Unlike [`checked_pane_start_dir`] this
/// takes no session facts — an explicit row never inherits, so there is no
/// session canonical to prove and no unrelated failure to add. A retargeted
/// alias or a swapped node refuses with the shared row wording instead of
/// following into a surprise destination.
///
/// # Errors
///
/// The no-row, unusable-row, unknown-seat, or moved/vanished-target refusal.
pub fn checked_explicit_pane_start_dir(meta: &Meta, slot: &str) -> Result<String, String> {
    let canonical = explicit_seat_row(meta, slot)?;
    check_seat_target_use(
        slot,
        &SeatTarget {
            canonical: canonical.clone(),
            provenance: SeatProvenance::Explicit,
        },
    )?;
    Ok(canonical.display().to_string())
}

/// Factual stem of an inherited-dir refusal: the door finding, no remedy.
pub(crate) fn inherited_dir_cause(
    session_dir: &str,
    error: &crate::doors::StrictDirError,
) -> String {
    use crate::doors::StrictDirError::{Absent, NotDirectory, Unreadable};
    let tail = match error {
        Absent { .. } => String::from("is gone"),
        NotDirectory { .. } => String::from("is not a directory"),
        Unreadable { kind, .. } => format!("cannot be read ({kind:?})"),
    };
    format!("the session directory '{session_dir}' {tail}")
}

/// An inherited session dir that fails its use check, worded for what it
/// is: no row, no retire — restore the session dir.
pub(crate) fn inherited_dir_refusal(
    session_dir: &str,
    error: &crate::doors::StrictDirError,
) -> String {
    format!(
        "{} — restore it before resuming this seat.",
        inherited_dir_cause(session_dir, error)
    )
}

/// A strict-door failure worded for the path it refused, with the remedy the
/// caller names.
fn strict_refusal(spelled: &str, error: &crate::doors::StrictDirError, remedy: &str) -> String {
    use crate::doors::StrictDirError::{Absent, NotDirectory, Unreadable};
    match error {
        Absent { .. } => format!("'{spelled}' is not there — {remedy}."),
        Unreadable { kind, .. } => format!("'{spelled}' cannot be read ({kind:?}) — {remedy}."),
        NotDirectory { .. } => format!("'{spelled}' is not a directory — {remedy}."),
    }
}
