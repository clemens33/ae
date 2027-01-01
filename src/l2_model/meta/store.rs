//! The guarded write path of the session meta: every function that locks,
//! journals or publishes it, and the pure replacement text those writers
//! compute.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use super::{
    CHAT_STYLE_PREFIX, CLIENT_PREFIX, CONFIG_HOME_BASE_PREFIX, CONFIG_HOME_PREFIX, ContextStamp,
    ContinuationFate, ContinuationPhase, ContinuationStep, Conversation, Discard, EffortProof,
    FILE, Fallback, HARNESS_SESSION_PREFIX, HARNESS_SESSION_PRIOR_PREFIX, LAUNCH_ID_PREFIX,
    LAUNCH_TIME_PREFIX, LAUNCHED_EFFORT_PREFIX, LAUNCHED_MODEL_PREFIX, LAUNCHED_PREFIX, Meta,
    MetaAgentRole, OBSERVED_EFFORT_PIN_PREFIX, OBSERVED_EFFORT_PREFIX, OBSERVED_MODEL_PIN_PREFIX,
    OBSERVED_MODEL_PREFIX, ObservedEdit, PROFILE_PREFIX, RESEAT_CONTINUATION, RESEAT_ORIGIN,
    ROSTER_BIN_PREFIX, ReseatContinuation, RewriteError, SEAT_PREFIX, SERVER_KEY, SERVER_KIND_KEY,
    STEER_CHECK, STEER_CHECK_PREFIX, STEER_FAMILY, STEER_OFF_PREFIX, STEER_OFF_START_PREFIX,
    STEER_START_PREFIX, SeatMove, ServerSelector, SteerRow, TIER_PREFIX, VERSION_PREFIX,
    VERSION_START_PREFIX, VOICE_PREFIX, claims_effort, effort_claims, effort_identity, first_value,
    is_observed_row_value, meta_agent_role, prior_with, raw_key, raw_lines, read_bytes, sole_value,
};

fn continuation_value(
    phase: ContinuationPhase,
    fate: ContinuationFate,
    launch: &str,
    copy: Option<&super::ContinuationCopy>,
) -> String {
    let mut row = format!("{}:{}:{launch}", phase.word(), fate.word());
    if let Some(copy) = copy {
        row.push(':');
        row.push_str(&copy.field());
    }
    row
}

/// Apply one transition under the same lock as launch publication. Only the
/// exact current obligation can change, including when a replacement races it.
pub(crate) fn advance_reseat_continuation(
    dir: &Path,
    expected: &ReseatContinuation,
    step: ContinuationStep,
) -> Result<bool, RewriteError> {
    let (from, to) = match step {
        ContinuationStep::Claim => (ContinuationPhase::Owed, Some(ContinuationPhase::Claimed)),
        ContinuationStep::Reopen => (ContinuationPhase::Claimed, Some(ContinuationPhase::Owed)),
        ContinuationStep::Confirm => (ContinuationPhase::Claimed, None),
    };
    let changed = std::cell::Cell::new(false);
    rewrite_under_lock(dir, |current| {
        let (owed, copy) = super::continuation_record(current.as_bytes())?;
        if expected.phase != from || &owed != expected {
            return None;
        }
        let value = to
            .map(|phase| continuation_value(phase, expected.fate, &expected.launch, copy.as_ref()));
        changed.set(true);
        Some(rewritten(current, RESEAT_CONTINUATION, value.as_deref()))
    })?;
    Ok(changed.get())
}

fn moved_continuation(text: &str, move_to: &SeatMove<'_>, requested: bool) -> Option<String> {
    if !move_to.orchestrator_continuation || meta_agent_role(text.as_bytes()) != MetaAgentRole::Role
    {
        return None;
    }
    let (fate, copy) = match move_to.conversation {
        Conversation::Carried { config_home, .. } => {
            let tool = crate::tool::ToolKind::from_binary_name(move_to.binary);
            let copy = if !requested && crate::watchdog::draws_account_prompt(tool) {
                super::ContinuationCopy::for_move(text, config_home)
            } else {
                None
            };
            (ContinuationFate::Carried, copy)
        }
        Conversation::Kept => (ContinuationFate::Kept, None),
        Conversation::Fresh { .. } | Conversation::Chosen { .. } => return None,
    };
    Some(continuation_value(
        ContinuationPhase::Owed,
        fate,
        move_to.launch_id,
        copy.as_ref(),
    ))
}

/// The seat's rows after that move — PURE, so every one of them is pinnable
/// without a session on disk.
///
/// WRITES the profile, the tool, the conversation the new tool
/// starts on, its launch token and its capture floor, and appends the OLD
/// conversation to the predecessor list tagged with the tool that owns it
/// ([`prior_with`]) — the whole point of the tag, since the successor's tool
/// reads a different store.
///
/// REMOVES as deliberately as it writes: the config home and its implicit base,
/// which belong to the tool that is LEAVING (`_run` records the new tool's own
/// at its first start, and a stale row would point the successor's reader at
/// the predecessor's store); the launch time, which would date a launch that
/// has not happened; the observed model with its pin, which would read as
/// drift the moment the new tool answers; and the recorded CLIENT override,
/// which a launch's `profile@client` put there for a profile this seat no
/// longer runs. The row is removed rather than emptied, because an empty
/// override is not the same fact as no override.
///
/// A PAIR move ([`SeatMove::pair`]) instead WRITES its client, collapsing any
/// earlier rows to one, and the replacement names the account it selects in
/// every arm: a FRESH move writes the pair's `config_home.<slot>` and implicit
/// base itself; a CARRIED move writes the account it was copied into, which
/// the caller builds from the same resolved account; a KEPT move leaves the
/// recorded rows, which the caller's keep proof found equal to it. So the
/// client is never published without its store.
#[cfg(test)]
pub(crate) fn reseated(text: &str, slot: &str, move_to: &SeatMove<'_>) -> String {
    reseated_from(text, slot, move_to, false)
}

fn cleared_launch_rows(slot: &str) -> Vec<(String, Option<String>)> {
    vec![
        (format!("{LAUNCH_TIME_PREFIX}{slot}"), None),
        (format!("{OBSERVED_MODEL_PREFIX}{slot}"), None),
        (format!("{OBSERVED_MODEL_PIN_PREFIX}{slot}"), None),
        (format!("{OBSERVED_EFFORT_PREFIX}{slot}"), None),
        (format!("{OBSERVED_EFFORT_PIN_PREFIX}{slot}"), None),
        (format!("{LAUNCHED_PREFIX}{slot}"), None),
        (format!("{LAUNCHED_MODEL_PREFIX}{slot}"), None),
        (format!("{LAUNCHED_EFFORT_PREFIX}{slot}"), None),
        // The release belongs to the harness that LEFT; the successor's own
        // start measures its own.
        (format!("{VERSION_PREFIX}{slot}"), None),
        (format!("{VERSION_START_PREFIX}{slot}"), None),
        // So does the chat style its start was handed.
        (format!("{CHAT_STYLE_PREFIX}{slot}"), None),
    ]
}

/// [`reseated`], for a move whose origin is `requested`: the orchestrator's
/// own queued reseat writes the launch-bound [`RESEAT_ORIGIN`] row beside its
/// continuation, and every other move of `main` clears it.
pub(crate) fn reseated_from(
    text: &str,
    slot: &str,
    move_to: &SeatMove<'_>,
    requested: bool,
) -> String {
    let mut rows: Vec<(String, Option<String>)> = vec![
        (
            format!("{PROFILE_PREFIX}{slot}"),
            Some(move_to.profile.to_owned()),
        ),
        (
            format!("{ROSTER_BIN_PREFIX}{slot}"),
            Some(move_to.binary.to_owned()),
        ),
        (format!("{}{slot}", super::HELD_PREFIX), None),
        (
            format!("{}{slot}", super::COMPOSE_PREFIX),
            move_to
                .profile
                .contains(':')
                .then(|| move_to.profile.to_owned()),
        ),
        (format!("{CLIENT_PREFIX}{slot}"), None),
        (
            format!("launch_id.{slot}"),
            Some(move_to.launch_id.to_owned()),
        ),
    ];
    rows.extend(cleared_launch_rows(slot));
    if slot == crate::watchdog::MAIN_SLOT {
        let continuation = moved_continuation(text, move_to, requested);
        let origin = continuation
            .as_ref()
            .filter(|_| requested)
            .map(|_| format!("requested:{}", move_to.launch_id));
        rows.push((RESEAT_CONTINUATION.to_owned(), continuation));
        rows.push((RESEAT_ORIGIN.to_owned(), origin));
    }
    match &move_to.conversation {
        Conversation::Fresh { id, .. } | Conversation::Chosen { id, .. } => {
            // A chosen conversation brings its account, and no floor: the
            // recorded one dates the conversation that was replaced.
            let (floor, chosen) = match &move_to.conversation {
                Conversation::Fresh { capture_floor, .. } => (Some(capture_floor), None),
                Conversation::Chosen { store, .. } => (None, Some(*store)),
                _ => (None, None),
            };
            let value = |key: &str| crate::lifecycle::meta_value(text.as_bytes(), key);
            let old_id = value(&format!("{HARNESS_SESSION_PREFIX}{slot}"));
            let old_binary = value(&format!("{ROSTER_BIN_PREFIX}{slot}"));
            let parsed = Meta::parse(text);
            let priors = parsed.harness_session_prior(slot);
            // A bare successor's store rows go: `_run` records its own at the
            // first start. A PAIR successor's account is already proven, and it
            // is published HERE, with the client that selects it.
            let pair = move_to.pair.as_ref();
            let store = chosen.or(pair.map(|pair| (pair.config_home, pair.config_home_base)));
            rows.push((
                format!("{CONFIG_HOME_PREFIX}{slot}"),
                store.map(|(home, _)| home.to_owned()),
            ));
            rows.push((
                format!("{CONFIG_HOME_BASE_PREFIX}{slot}"),
                store.and_then(|(_, base)| base.map(str::to_owned)),
            ));
            rows.push((
                format!("{HARNESS_SESSION_PREFIX}{slot}"),
                Some((*id).to_owned()),
            ));
            rows.push((
                format!("capture_floor.{slot}"),
                floor.map(ToString::to_string),
            ));
            // A fresh conversation has been handed no context yet: the stamp
            // of the setup that left is no claim about it. `_run` records its
            // own at the first start.
            rows.push((format!("context.{slot}"), None));
            // A predecessor row is written only when there is a conversation to
            // keep: a seat whose id never resolved has nothing to hand on, and
            // `prior_with` refuses an id it cannot judge rather than recording
            // a guess.
            let same = chosen.is_some() && old_id == **id;
            if let Some(row) = prior_with(&priors, &old_id, &old_binary).filter(|_| !same) {
                rows.push((format!("{HARNESS_SESSION_PRIOR_PREFIX}{slot}"), Some(row)));
            }
        }
        // EVERY ROW THE FRESH ARM TOUCHES IS LEFT ALONE HERE, deliberately:
        // `harness_session.<slot>` because the seat still holds it,
        // `capture_floor.<slot>` because a retained exact conversation keeps
        // the floor it was born under, and `harness_session_prior.<slot>`
        // because nothing was abandoned. The store rows are the only ones that
        // move, and they move together.
        Conversation::Carried {
            config_home,
            config_home_base,
        } => {
            rows.push((
                format!("{CONFIG_HOME_PREFIX}{slot}"),
                Some((*config_home).to_owned()),
            ));
            rows.push((
                format!("{CONFIG_HOME_BASE_PREFIX}{slot}"),
                config_home_base.map(str::to_owned),
            ));
        }
        Conversation::Kept => {}
    }
    // A pair's client is written AFTER the removal above, so whatever rows the
    // seat had collapse to exactly one. Its account is in this same replacement
    // in every arm: the fresh arm writes it, a carried one names the account it
    // was copied into, and a kept one stays in the account `keeps` proved is it.
    if let Some(pair) = move_to.pair.as_ref() {
        rows.push((
            format!("{CLIENT_PREFIX}{slot}"),
            Some(pair.client.to_owned()),
        ));
    }
    // The tier is the owner's, not the setup's: written only when this move
    // chose one, and otherwise kept exactly as it was.
    if let Some(tier) = move_to.tier {
        rows.push((format!("{TIER_PREFIX}{slot}"), Some(tier.word().to_owned())));
    }
    let next = rows.iter().fold(text.to_owned(), |document, (key, value)| {
        rewritten(&document, key, value.as_deref())
    });
    // The effort and steer records belong to the setup that is leaving, carried
    // or not.
    let next = String::from_utf8_lossy(&without_effort(next.as_bytes(), slot)).into_owned();
    without_steer(&next, slot)
}

/// `text` without any claim of `slot`'s busy-steer record, bare ones included.
fn without_steer(text: &str, slot: &str) -> String {
    STEER_FAMILY.iter().fold(text.to_owned(), |text, prefix| {
        without_claims(&text, &format!("{prefix}{slot}"))
    })
}

/// Only a missing launch row proves a legacy seat. A damaged or repeated
/// claim cannot identify the launch, even if both snapshots carry it.
pub(crate) fn seat_move_launch<'a>(
    bytes: &'a [u8],
    slot: &str,
) -> Result<Option<&'a str>, &'static str> {
    let key = format!("{LAUNCH_ID_PREFIX}{slot}");
    if !raw_lines(bytes).any(|line| raw_key(line) == key.as_bytes()) {
        return Ok(None);
    }
    sole_claim(bytes, &key)
        .and_then(|value| std::str::from_utf8(value).ok())
        .filter(|value| is_observed_row_value(value))
        .map(Some)
        .ok_or("damaged or duplicate launch row")
}

/// Test a move from the current launch. A guard miss is a successful no-op.
#[cfg(test)]
pub(crate) fn publish_seat_move(
    dir: &Path,
    slot: &str,
    agent: &str,
    move_to: &SeatMove<'_>,
) -> Result<(), RewriteError> {
    let bytes = read_bytes(dir).map_err(RewriteError::NotWritten)?;
    let proven = seat_move_launch(&bytes, slot)
        .map_err(|why| RewriteError::NotWritten(io::Error::other(why)))?;
    publish_seat_move_from(dir, slot, agent, proven, move_to, false, false)
}

/// The test callers check the resulting document and accept a skipped write.
#[cfg(test)]
pub(crate) fn publish_seat_move_from(
    dir: &Path,
    slot: &str,
    agent: &str,
    proven: Option<&str>,
    move_to: &SeatMove<'_>,
    requested: bool,
    no_slim: bool,
) -> Result<(), RewriteError> {
    publish_proven_seat_move(dir, slot, agent, proven, move_to, requested, no_slim).map(|_| ())
}

/// Publish the launch, its origin and any explicit return to an ordinary
/// launch together. Only `Ok(true)` permits the caller to start the seat.
/// A rejected or unchanged transform skips both the effort journal and write
/// and returns `Ok(false)`. Journal and publication errors propagate.
///
/// The lifecycle lock excludes another reseat. A retire and spawn can still
/// reuse both the slot and the name, so verify both proofs under the meta lock.
pub(crate) fn publish_proven_seat_move(
    dir: &Path,
    slot: &str,
    agent: &str,
    proven: Option<&str>,
    move_to: &SeatMove<'_>,
    requested: bool,
    no_slim: bool,
) -> Result<bool, RewriteError> {
    let mut matched = false;
    rewrite_journaled(
        dir,
        |current| {
            if seat_move_launch(current.as_bytes(), slot).ok()? != proven {
                return None;
            }
            let next = seat_move_from(current, slot, agent, move_to, requested)?;
            matched = true;
            Some(if no_slim {
                rewritten(&next, &format!("slim.{slot}"), None)
            } else {
                next
            })
        },
        |current| {
            effort_discard(
                dir,
                current,
                slot,
                agent,
                crate::effort_journal::Discarded::Reseat,
            )
        },
    )?;
    Ok(matched)
}

/// Journal the end of the seat's effort record before a reseat or a retire drops
/// it: ONE watchdog `effort-discarded`, ref the record's episode (empty for a
/// damaged record), summary `why`, decided and appended under the journal lock.
/// The caller holds the meta lock. A seat without an `effort.<slot>` line reads
/// no journal. A journal that already ends the record's episode — this path's
/// own discard or another path's one whose publish failed — is reused, never
/// written twice; an unterminated tail is terminated first
/// ([`journal_records`]), so the watchdog reads exactly one ending. `Err` when
/// the journal could not be read or appended: the caller then publishes
/// nothing.
pub(crate) fn effort_discard(
    dir: &Path,
    current: &str,
    slot: &str,
    agent: &str,
    why: crate::effort_journal::Discarded,
) -> io::Result<()> {
    let bytes = current.as_bytes();
    if effort_claims(bytes, slot).is_empty() {
        return Ok(());
    }
    let parsed = Meta::parse(current);
    let episode = parsed.effort(slot).episode();
    let session = String::from_utf8_lossy(first_value(bytes, "session").unwrap_or_default());
    let session_id = parsed.session_id().unwrap_or_default();
    let seat = crate::effort_journal::DiscardSeat {
        session: &session,
        session_id,
        slot,
        agent,
    };
    let line =
        crate::effort_journal::discard_line(crate::time::Timestamp::now(), &seat, episode, why);
    let key = crate::events::SessionKey::new(&session, session_id);
    let appended = crate::store::open(dir).append_event_decided(|journal| {
        let bytes = match journal {
            crate::store::SourceRead::Absent => Vec::new(),
            crate::store::SourceRead::Ready(bytes) => bytes,
            crate::store::SourceRead::Invalid(why) | crate::store::SourceRead::Unreadable(why) => {
                return Err(Some(why));
            }
        };
        let (events, settle) = journal_records(&bytes);
        if crate::effort_journal::ended(&events, key, slot, agent, episode) {
            // An ending in the unterminated tail becomes a complete record.
            return if settle {
                Ok("\n".to_owned())
            } else {
                Err(None)
            };
        }
        Ok(format!("{}{line}\n", if settle { "\n" } else { "" }))
    });
    match appended {
        Ok(Ok(()) | Err(None)) => Ok(()),
        Ok(Err(Some(why))) => Err(io::Error::other(format!(
            "the journal is unreadable: {why}"
        ))),
        Err(why) => Err(io::Error::other(why.to_string())),
    }
}

/// The journal's records as the effort reseat judges them: every complete
/// (LF-terminated) record, as `watchdog_daemon::read_events` frames them, then
/// the unterminated tail when it parses as a record; and whether the journal
/// ends without an LF, so the next append must first terminate that tail. A
/// tail that parses becomes the complete record it claims to be; one that
/// does not becomes its own damaged line instead of gluing onto the append.
fn journal_records(bytes: &[u8]) -> (Vec<crate::events::Event>, bool) {
    let parse = |line: &[u8]| crate::events::Event::parse_line(&String::from_utf8_lossy(line)).ok();
    let mut events: Vec<crate::events::Event> = crate::event_text::read_lines(bytes)
        .into_iter()
        .filter_map(parse)
        .collect();
    let complete = crate::event_text::complete_prefix(bytes).len();
    let tail = &bytes[complete..];
    events.extend(parse(tail));
    (events, !tail.is_empty())
}

/// The guarded replacement itself — PURE, so the guard is pinnable without a
/// session on disk. `None` means WRITE NOTHING: either a different seat holds
/// the slot now, or the move changes not one byte.
#[cfg(test)]
pub(super) fn seat_move_for(
    current: &str,
    slot: &str,
    agent: &str,
    move_to: &SeatMove<'_>,
) -> Option<String> {
    seat_move_from(current, slot, agent, move_to, false)
}

/// [`seat_move_for`] for a move whose origin is `requested`.
fn seat_move_from(
    current: &str,
    slot: &str,
    agent: &str,
    move_to: &SeatMove<'_>,
    requested: bool,
) -> Option<String> {
    let seated = crate::lifecycle::meta_value(current.as_bytes(), &format!("{SEAT_PREFIX}{slot}"));
    if seated != agent {
        return None;
    }
    let next = reseated_from(current, slot, move_to, requested);
    super::raw_composed_seat(current.as_bytes(), slot).ok()?;
    super::raw_composed_seat(next.as_bytes(), slot).ok()?;
    (next != current).then_some(next)
}

/// `text` with `key` set to `value`, or removed when `value` is `None` — the
/// frozen helpers' awk, byte for byte (measured against it):
#[must_use]
pub fn rewritten(text: &str, key: &str, value: Option<&str>) -> String {
    let mut out = String::new();
    let mut updated = false;
    let mut records: Vec<&str> = text.split('\n').collect();
    // A final empty segment is the terminator of the last record, not a record.
    if records.last() == Some(&"") {
        records.pop();
    }
    for record in records {
        let record_key = record.split_once('=').map_or(record, |(k, _)| k);
        if record_key == key {
            if let Some(value) = value {
                out.push_str(key);
                out.push('=');
                out.push_str(value);
                out.push('\n');
                updated = true;
            }
            continue;
        }
        out.push_str(record);
        out.push('\n');
    }
    if let Some(value) = value
        && !updated
    {
        out.push_str(key);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    }
    out
}

/// Set (`Some`) or remove (`None`) `key` in the `meta` at `dir`, under
/// `meta.lock`, by rewriting a temp file and renaming it over, durably: the
/// temp is synced before the
/// rename, and the directory is synced after it, because a synced inode
/// behind an unsynced directory entry is a meta that can revert on a crash
/// while the event announcing it survives.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when nothing visible changed — the lock not
/// acquired within the bound, an absent meta on a SET (an unset of an absent
/// meta is `Ok`),
/// or any read, write, sync or rename failure. [`RewriteError::Unknown`] when
/// the rename returned but the directory sync did not.
pub fn rewrite(dir: &Path, key: &str, value: Option<&str>) -> Result<(), RewriteError> {
    rewrite_rows(dir, &[(key, value)])
}

/// Set (`Some`) or clear (`None`) `context.<slot>`, the context version the
/// start of `launch_id` handed that seat, under the meta lock and only while
/// that start is still the seat's current one: the slot must still be seated
/// and `launch_id.<slot>` must still be `launch_id`. An old start can therefore
/// neither stamp nor clear the seat a later launch replaced. Every claim of the
/// row is replaced by one, so a repeated row never survives a write, and a row
/// that already says it is left as it is.
///
/// Returns whether the guard held: `false` means nothing was written because
/// this start no longer owns the slot.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_context(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    version: Option<u32>,
) -> Result<bool, RewriteError> {
    let held = std::cell::Cell::new(false);
    rewrite_under_lock(dir, |current| {
        let seated = Meta::parse(current)
            .roster()
            .iter()
            .any(|entry| entry.slot == slot);
        let recorded = sole_value(current.as_bytes(), &format!("launch_id.{slot}"));
        if !seated || launch_id.is_empty() || recorded != Some(launch_id.as_bytes()) {
            return None;
        }
        held.set(true);
        let key = format!("context.{slot}");
        let parsed = Meta::parse(current).context_stamp(slot);
        let cleared = rewritten(current, &key, None);
        match (version, parsed) {
            (Some(version), ContextStamp::Valid(now)) if now == version => None,
            (Some(version), _) => Some(rewritten(&cleared, &key, Some(&version.to_string()))),
            (None, _) => (cleared != current).then_some(cleared),
        }
    })?;
    Ok(held.get())
}

/// Record what the tool start `launch_id` measured of the harness in `slot`:
/// `version.<slot>`, replaced whole, or removed when `seen` is `None`
/// (`version_probe` is off, so a row an earlier start wrote no longer
/// describes this one). Guarded like [`set_context`]: nothing is written
/// unless the slot is a roster seat and `launch_id.<slot>` is still
/// `launch_id`, so an old start can neither stamp nor clear the seat a later
/// launch replaced. A row that already says it is left as it is.
///
/// `start` is `version_start.<slot>`, the start that asked
/// (`<slot>:<launch_id>:<pid>:<identity>`), written in this SAME rewrite and
/// only beside a release; `None`, or no `seen`, removes it. The release and
/// its start are therefore one identity: a failed write leaves the older
/// start's pair whole, and that pair names a process no later start is.
///
/// `steer` is the busy-steer record of the same start: `steer_start.<slot>` with
/// `steer_check.<slot>`, or `steer_off.<slot>` with `steer_off_start.<slot>` when
/// that start is named. This rewrite removes every such row and writes the ones
/// given, beside a release or not.
///
/// Returns whether the guard held.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_version(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    seen: Option<&crate::toolversion::Seen>,
    start: Option<&str>,
    steer: Option<SteerRow<'_>>,
) -> Result<bool, RewriteError> {
    let held = std::cell::Cell::new(false);
    rewrite_under_lock(dir, |current| {
        let seated = Meta::parse(current)
            .roster()
            .iter()
            .any(|entry| entry.slot == slot);
        let recorded = sole_value(current.as_bytes(), &format!("launch_id.{slot}"));
        if !seated || launch_id.is_empty() || recorded != Some(launch_id.as_bytes()) {
            return None;
        }
        held.set(true);
        let key = format!("{VERSION_PREFIX}{slot}");
        let start_key = format!("{VERSION_START_PREFIX}{slot}");
        let cleared = rewritten(&rewritten(current, &key, None), &start_key, None);
        let next = match seen {
            Some(seen) => {
                let next = rewritten(&cleared, &key, Some(&seen.row()));
                match start {
                    Some(start) => rewritten(&next, &start_key, Some(start)),
                    None => next,
                }
            }
            None => cleared,
        };
        let steer_start = format!("{STEER_START_PREFIX}{slot}");
        let check = format!("{STEER_CHECK_PREFIX}{slot}");
        let steer_off = format!("{STEER_OFF_PREFIX}{slot}");
        let off_start = format!("{STEER_OFF_START_PREFIX}{slot}");
        let next = without_steer(&next, slot);
        let next = match steer {
            Some(SteerRow::Start(value)) => {
                let next = rewritten(&next, &steer_start, Some(value));
                rewritten(&next, &check, Some(STEER_CHECK))
            }
            Some(SteerRow::Off(word, start)) => {
                let next = rewritten(&next, &steer_off, Some(word));
                rewritten(&next, &off_start, start)
            }
            None => next,
        };
        (next != current).then_some(next)
    })?;
    Ok(held.get())
}

/// Record that the seat at `slot`, launch `launch_id`, holds charter
/// `version`: `charter.<slot>` and `charter_launch.<slot>`, with no pending
/// claim left. Guarded like [`set_context`]: nothing is written unless
/// `launch_id.<slot>` is still `launch_id`, which the return says.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_charter(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    version: u32,
) -> Result<bool, RewriteError> {
    charter_rewrite(dir, slot, launch_id, |current| {
        let next = rewritten(
            current,
            &format!("charter.{slot}"),
            Some(&version.to_string()),
        );
        let next = rewritten(&next, &format!("charter_launch.{slot}"), Some(launch_id));
        rewritten(&next, &format!("charter_pending.{slot}"), None)
    })
}

/// Claim the one charter update of launch `launch_id` the way a core before
/// render-scoped claims ([`claim_instructions`]) did: `charter_pending.<slot>`.
/// The watchdog still honours such a claim and never sends that launch a turn
/// again, but no longer takes one; tests build that legacy state with it. The
/// claim is granted, under the meta lock, only while `launch_id.<slot>` is
/// still `launch_id`, no claim of that launch exists, and the launch does not
/// already hold charter `version`; the return says whether this call took it.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
#[cfg(test)]
pub(crate) fn claim_charter(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    version: u32,
) -> Result<bool, RewriteError> {
    let claimed = std::cell::Cell::new(false);
    rewrite_under_lock(dir, |current| {
        let bytes = current.as_bytes();
        let row = |key: &str| sole_value(bytes, &format!("{key}.{slot}"));
        let ours = Some(launch_id.as_bytes());
        if launch_id.is_empty() || row("launch_id") != ours || row("charter_pending") == ours {
            return None;
        }
        let holds = row("charter_launch") == ours
            && row("charter")
                .and_then(|value| std::str::from_utf8(value).ok())
                .and_then(|value| value.parse::<u32>().ok())
                .is_some_and(|held| held >= version);
        if holds {
            return None;
        }
        claimed.set(true);
        Some(rewritten(
            current,
            &format!("charter_pending.{slot}"),
            Some(launch_id),
        ))
    })?;
    Ok(claimed.get())
}

/// Record that the seat at `slot`, launch `launch_id`, holds the owner rules
/// whose fingerprint is `held` (`-` when it holds none): `rules.<slot>` and
/// `rules_launch.<slot>`, with no pending claim left. Guarded like
/// [`set_charter`]: nothing is written unless `launch_id.<slot>` is still
/// `launch_id`, which the return says.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_rules(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    held: &str,
) -> Result<bool, RewriteError> {
    charter_rewrite(dir, slot, launch_id, |current| {
        let next = rewritten(current, &format!("rules.{slot}"), Some(held));
        let next = rewritten(&next, &format!("rules_launch.{slot}"), Some(launch_id));
        rewritten(&next, &format!("rules_pending.{slot}"), None)
    })
}

/// The fingerprint of the update launch `launch_id` of `slot` claimed and never
/// settled: a landed turn clears the claim, a refusal before submit drops it,
/// so what stays is a turn that may have been pasted. A claim of another launch
/// is nobody's news here.
fn unsettled_rules<'a>(meta: &'a [u8], slot: &str, launch_id: &str) -> Option<&'a [u8]> {
    sole_value(meta, &format!("rules_pending.{slot}"))?
        .strip_prefix(format!("{launch_id}:").as_bytes())
}

/// Whether launch `launch_id` of `slot`, whose meta reads `meta`, still owes
/// the owner-rules update that makes it hold the fingerprint `wanted`. The
/// meta must still name that launch. What the seat may hold is the launch's
/// unsettled claim when it has one (that turn may have been pasted) and else
/// its stamp (`rules.<slot>` beside `rules_launch.<slot>`; none held when the
/// stamp is another launch's or absent). The update is owed unless that is
/// `wanted`, so a file restored to the stamped bytes after an unconfirmed turn
/// of other bytes still gets one corrective turn, and the same bytes are never
/// sent twice. [`claim_rules`] and the watchdog's lock-free pre-check read it,
/// so they cannot disagree.
#[must_use]
pub(crate) fn rules_owed(meta: &[u8], slot: &str, launch_id: &str, wanted: &str) -> bool {
    let row = |key: &str| sole_value(meta, &format!("{key}.{slot}"));
    if launch_id.is_empty() || row("launch_id") != Some(launch_id.as_bytes()) {
        return false;
    }
    let stamped = if row("rules_launch") == Some(launch_id.as_bytes()) {
        row("rules").unwrap_or(b"-")
    } else {
        b"-"
    };
    unsettled_rules(meta, slot, launch_id).unwrap_or(stamped) != wanted.as_bytes()
}

/// Claim the one owner-rules update `wanted` (a fingerprint, or `-` for no
/// rules) of launch `launch_id` before its first key: `rules_pending.<slot>`
/// holds `<launch id>:<wanted>`. The claim is granted, under the meta lock,
/// only while the update is still owed ([`rules_owed`]); the return says
/// whether this call took it. A claim over an earlier unsettled claim of other
/// bytes first stamps those bytes as held, because that turn may be in force:
/// a refusal before submit then drops only the new claim and the debt stays.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn claim_rules(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    wanted: &str,
) -> Result<bool, RewriteError> {
    let claimed = std::cell::Cell::new(false);
    rewrite_under_lock(dir, |current| {
        if !rules_owed(current.as_bytes(), slot, launch_id, wanted) {
            return None;
        }
        claimed.set(true);
        let mut next = current.to_owned();
        if let Some(prior) = unsettled_rules(current.as_bytes(), slot, launch_id) {
            let prior = std::str::from_utf8(prior).unwrap_or("?");
            next = rewritten(&next, &format!("rules.{slot}"), Some(prior));
            next = rewritten(&next, &format!("rules_launch.{slot}"), Some(launch_id));
        }
        Some(rewritten(
            &next,
            &format!("rules_pending.{slot}"),
            Some(&format!("{launch_id}:{wanted}")),
        ))
    })?;
    Ok(claimed.get())
}

/// Drop the claim `wanted` of launch `launch_id` after a refusal that provably
/// came before any submit, so a later cycle may try again. Guarded like
/// [`set_charter`]; a claim of another launch or of other content stays.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn release_rules(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    wanted: &str,
) -> Result<bool, RewriteError> {
    let key = format!("rules_pending.{slot}");
    let claim = format!("{launch_id}:{wanted}");
    charter_rewrite(dir, slot, launch_id, |current| {
        if sole_value(current.as_bytes(), &key) == Some(claim.as_bytes()) {
            rewritten(current, &key, None)
        } else {
            current.to_owned()
        }
    })
}

/// The per-slot row that records what a launch handed its seat at start.
const INSTRUCTIONS_PREFIX: &str = "instructions.";

/// Record what launch `launch_id` of `slot` handed its seat at start:
/// `instructions.<slot>` holds `<launch id>:<fingerprint>` of the rendered
/// context, and goes when `held` is `None`, a start that handed the seat none.
/// Every earlier claim on the key, a repeat or a bare or CR-ended one
/// included, is removed first, so one start repairs a damaged row. Guarded
/// like [`set_charter`]: nothing is written unless `launch_id.<slot>` is still
/// `launch_id`, which the return says.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_instructions(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    held: Option<&str>,
) -> Result<bool, RewriteError> {
    let key = format!("{INSTRUCTIONS_PREFIX}{slot}");
    let pending = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    let sent = format!("{INSTRUCTIONS_SENT_PREFIX}{slot}");
    let value = held.map(|held| format!("{launch_id}:{held}"));
    charter_rewrite(dir, slot, launch_id, |current| {
        let cleared = without_claims(&without_claims(current, &key), &pending);
        let cleared = without_claims(&cleared, &sent);
        match &value {
            Some(value) => rewritten(&cleared, &key, Some(value)),
            None => cleared,
        }
    })
}

/// `text` without any line that claims `key` by its [`raw_key`], bare and
/// CR-ended claims included; every other line byte for byte.
fn without_claims(text: &str, key: &str) -> String {
    text.split_inclusive('\n')
        .filter(|line| raw_key(line.trim_end_matches('\n').as_bytes()) != key.as_bytes())
        .collect()
}

/// The per-slot row that records every update turn a launch claimed and never
/// settled: `<launch id>:<fingerprint>[,<fingerprint>]*`.
const INSTRUCTIONS_PENDING_PREFIX: &str = "instructions_pending.";

/// What the uncertain record of one launch says.
enum Uncertain<'a> {
    /// No update turn of this launch is open.
    Clear,
    /// The fingerprints this launch claimed and never settled: each turn may
    /// have been pasted.
    Open(Vec<&'a [u8]>),
    /// The record cannot be read, so every fingerprint counts as uncertain.
    Damaged,
}

/// Whether `bytes` is a SHA-256 in lowercase hex.
fn is_fingerprint(bytes: &[u8]) -> bool {
    bytes.len() == 64
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

/// Whether `meta` names exactly one `launch_id.<slot>` claim, and it is the
/// nonempty `launch_id`.
fn names_launch(meta: &[u8], slot: &str, launch_id: &str) -> bool {
    !launch_id.is_empty()
        && sole_claim(meta, &format!("{LAUNCH_ID_PREFIX}{slot}")) == Some(launch_id.as_bytes())
}

/// The uncertain record of launch `launch_id` of `slot`. Claims are counted by
/// key, bare and CR-ended ones included, and a claim whose value holds a CR
/// is damaged whatever launch it names. No claim, or one claim that a
/// nonempty prefix of ASCII alphanumerics, `-`, `_` and `.` before a `:`
/// proves another launch's, is [`Uncertain::Clear`]. One claim of this launch
/// whose list is one or more lowercase SHA-256 fingerprints, comma-separated,
/// is [`Uncertain::Open`]. Everything else is [`Uncertain::Damaged`].
fn uncertain<'a>(meta: &'a [u8], slot: &str, launch_id: &str) -> Uncertain<'a> {
    let key = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    let mut claims = raw_lines(meta).filter(|line| raw_key(line) == key.as_bytes());
    let Some(line) = claims.next() else {
        return Uncertain::Clear;
    };
    if claims.next().is_some() {
        return Uncertain::Damaged;
    }
    let Some(value) = line
        .strip_prefix(key.as_bytes())
        .and_then(|rest| rest.strip_prefix(b"="))
    else {
        return Uncertain::Damaged;
    };
    if value.contains(&b'\r') {
        return Uncertain::Damaged;
    }
    if let Some(list) = value.strip_prefix(format!("{launch_id}:").as_bytes()) {
        let elements: Vec<&[u8]> = list.split(|byte| *byte == b',').collect();
        return if elements.iter().all(|element| is_fingerprint(element)) {
            Uncertain::Open(elements)
        } else {
            Uncertain::Damaged
        };
    }
    match value.iter().position(|byte| *byte == b':') {
        Some(at)
            if at > 0
                && value[..at].iter().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                }) =>
        {
            Uncertain::Clear
        }
        _ => Uncertain::Damaged,
    }
}

/// Whether launch `launch_id` of `slot`, whose meta reads `meta`, is owed the
/// update turn that hands its seat the render whose fingerprint is `wanted`.
/// The meta must still name that launch. A damaged uncertain record owes
/// nothing, and neither does a `wanted` this launch already claimed and never
/// settled: that turn may have been pasted. Otherwise the turn is owed when
/// the confirmed stamp ([`instructions_held`]) is not `wanted`, or when an
/// uncertain turn of other bytes is open, because the seat may follow those
/// now: a render restored to the stamped bytes after an unconfirmed turn gets
/// one corrective turn. [`claim_instructions`] and the watchdog's lock-free
/// pre-check read it, so they cannot disagree.
#[must_use]
pub fn instructions_owed(meta: &[u8], slot: &str, launch_id: &str, wanted: &str) -> bool {
    if !names_launch(meta, slot, launch_id) {
        return false;
    }
    match uncertain(meta, slot, launch_id) {
        Uncertain::Damaged => false,
        Uncertain::Open(open) => !open.contains(&wanted.as_bytes()),
        Uncertain::Clear => instructions_held(meta, slot, launch_id) != Some(wanted),
    }
}

/// Whether the update turn of `wanted` to launch `launch_id` of `slot` is
/// claimed and never settled, so it may have been pasted: `wanted` is in the
/// launch's uncertain record, or that record is damaged. `false` when the
/// meta does not name the launch.
#[must_use]
pub fn instructions_unsettled(meta: &[u8], slot: &str, launch_id: &str, wanted: &str) -> bool {
    names_launch(meta, slot, launch_id)
        && match uncertain(meta, slot, launch_id) {
            Uncertain::Damaged => true,
            Uncertain::Open(open) => open.contains(&wanted.as_bytes()),
            Uncertain::Clear => false,
        }
}

/// Whether any update turn to launch `launch_id` of `slot` is claimed and
/// never settled, or its uncertain record is damaged: while one is, no reader
/// may call the seat's instructions current. `false` when the meta does not
/// name the launch.
#[must_use]
pub fn instructions_uncertain(meta: &[u8], slot: &str, launch_id: &str) -> bool {
    names_launch(meta, slot, launch_id)
        && !matches!(uncertain(meta, slot, launch_id), Uncertain::Clear)
}

/// Claim the update turn of `wanted` (a render fingerprint) to launch
/// `launch_id` before its first key: `wanted` joins the launch's uncertain
/// record `instructions_pending.<slot>`. Granted, under the meta lock, only
/// while the record is not damaged, does not hold `wanted` already, and the
/// turn is owed ([`instructions_owed`]) or `charter_behind` says the launch
/// recorded an older charter than the one this render teaches. A row of
/// another launch is replaced. The confirmed stamp is never written here; the
/// return says whether this call took the claim.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn claim_instructions(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    wanted: &str,
    charter_behind: bool,
) -> Result<bool, RewriteError> {
    claim_with(
        dir,
        (slot, launch_id),
        wanted,
        charter_behind,
        || true,
        || Ok(()),
    )
}

/// [`claim_instructions`] for a seat whose proof file ([`crate::policy`]) must
/// name `wanted` as possibly seen BEFORE the claim stands, in one hold of the
/// lock: a failed exposure takes no claim. `attempt` owns the exposure when it
/// is new. No claim either once the proof names another start than `start`, the
/// one the attempt looked at.
///
/// # Errors
///
/// As [`claim_instructions`], and when the exposure cannot be recorded.
pub(crate) fn claim_exposed(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    (attempt, start): (&str, Option<&str>),
) -> Result<bool, RewriteError> {
    claim_with(
        dir,
        (slot, launch_id),
        wanted,
        false,
        || crate::policy::files::proved_start(dir, slot).as_deref() == start,
        || crate::policy::files::expose(dir, slot, wanted, attempt),
    )
}

fn claim_with(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    charter_behind: bool,
    owns: impl Fn() -> bool,
    expose: impl FnOnce() -> io::Result<()>,
) -> Result<bool, RewriteError> {
    let key = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    let claimed = std::cell::Cell::new(false);
    let decide = |current: &str| {
        let bytes = current.as_bytes();
        if !is_fingerprint(wanted.as_bytes()) || !names_launch(bytes, slot, launch_id) || !owns() {
            return None;
        }
        let open = match uncertain(bytes, slot, launch_id) {
            Uncertain::Damaged => return None,
            Uncertain::Open(open) => open,
            Uncertain::Clear => Vec::new(),
        };
        if open.contains(&wanted.as_bytes())
            || !(charter_behind || instructions_owed(bytes, slot, launch_id, wanted))
        {
            return None;
        }
        let mut list: Vec<&str> = open
            .iter()
            .filter_map(|element| std::str::from_utf8(element).ok())
            .collect();
        list.push(wanted);
        claimed.set(true);
        Some(rewritten(
            &without_claims(current, &key),
            &key,
            Some(&format!("{launch_id}:{}", list.join(","))),
        ))
    };
    rewrite_journaled(dir, decide, |_| expose())?;
    Ok(claimed.get())
}

/// Drop the claim of `wanted` from the uncertain record of launch `launch_id`
/// after a refusal that provably came before any submit, so a later cycle may
/// try again; the row goes when nothing else is open. Guarded like
/// [`set_charter`]; a damaged record, another launch's row and any other
/// fingerprint stay.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn release_instructions(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    wanted: &str,
) -> Result<bool, RewriteError> {
    release_with(dir, (slot, launch_id), wanted, || true, || {})
}

/// [`release_instructions`] for `attempt`, which read `start` as the process of
/// the proof when it claimed. A resume keeps the launch and clears the claims,
/// so a claim that stands beside another start belongs to that start and stays.
/// Then takes back, in the same hold, only the exposure `attempt` added. A failure to take it back leaves the seat stale,
/// which is no false proof, so it is returned beside the release.
///
/// # Errors
///
/// As [`release_instructions`].
pub(crate) fn release_exposed(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    (attempt, start): (&str, Option<&str>),
) -> Result<io::Result<()>, RewriteError> {
    let mut taken = Ok(());
    release_with(
        dir,
        (slot, launch_id),
        wanted,
        || crate::policy::files::proved_start(dir, slot).as_deref() == start,
        || taken = crate::policy::files::refused(dir, slot, wanted, attempt),
    )?;
    Ok(taken)
}

fn release_with(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    owns: impl Fn() -> bool,
    after: impl FnOnce(),
) -> Result<bool, RewriteError> {
    let key = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    let edit = |current: &str| {
        if !owns() {
            return current.to_owned();
        }
        let Uncertain::Open(open) = uncertain(current.as_bytes(), slot, launch_id) else {
            return current.to_owned();
        };
        if !open.contains(&wanted.as_bytes()) {
            return current.to_owned();
        }
        let rest: Vec<&str> = open
            .iter()
            .filter(|element| **element != wanted.as_bytes())
            .filter_map(|element| std::str::from_utf8(element).ok())
            .collect();
        let cleared = without_claims(current, &key);
        if rest.is_empty() {
            cleared
        } else {
            rewritten(
                &cleared,
                &key,
                Some(&format!("{launch_id}:{}", rest.join(","))),
            )
        }
    };
    charter_rewrite_then(dir, slot, launch_id, edit, after)
}

/// Record a landed update turn: launch `launch_id` of `slot` now holds the
/// render whose fingerprint is `wanted`. One guarded rewrite sets the confirmed
/// stamp `instructions.<slot>`, removes every claim of the launch's uncertain
/// record (a landed turn supersedes the older uncertainty), and with
/// `charter`, the charter that render teaches, also stamps `charter.<slot>`
/// and `charter_launch.<slot>` and drops `charter_pending.<slot>`. Guarded like
/// [`set_charter`]: nothing is written unless `launch_id.<slot>` is still
/// `launch_id`, which the return says.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn land_instructions(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    wanted: &str,
    charter: Option<u32>,
) -> Result<bool, RewriteError> {
    charter_rewrite(dir, slot, launch_id, |current| {
        landed(current, (slot, launch_id), wanted, charter, false)
    })
}

/// Settle a turn of `wanted` that may have reached `slot`, in one hold of the
/// lock. The proof that stands NOW keeps it for good, whichever start ran. A
/// turn that `landed` is also stamped as [`land_instructions`] does, and in
/// `instructions_sent.<slot>`, which tells a TURN from a start's own argv: only
/// while the proof names `start`, the one the turn was claimed for, because the
/// claims and stamps of a later start are its own. The inner result is the
/// exposure's.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename of
/// the meta failed.
pub(crate) fn settle_pasted(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    start: Option<&str>,
    has_landed: bool,
) -> Result<io::Result<()>, RewriteError> {
    let _held = lock(dir).map_err(RewriteError::NotWritten)?;
    let own = crate::policy::files::proved_start(dir, slot).as_deref() == start;
    let kept = crate::policy::files::possibly_pasted(dir, slot, wanted);
    if has_landed && own {
        edit_held(dir, (slot, launch_id), |current| {
            landed(current, (slot, launch_id), wanted, None, true)
        })?;
    }
    Ok(kept)
}

/// Name the held text `was` of a launch `now`, in the proof and then in the
/// meta rows: a failure between them leaves the full update owed.
pub(crate) fn rename_digest(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    (was, now): (&str, &str),
) -> Result<(), RewriteError> {
    let _held = lock(dir).map_err(RewriteError::NotWritten)?;
    let bytes = read_bytes(dir).map_err(RewriteError::NotWritten)?;
    // A claim opened since the caller looked must survive, so nothing moves.
    if instructions_held(&bytes, slot, launch_id) != Some(was)
        || instructions_uncertain(&bytes, slot, launch_id)
    {
        return Ok(());
    }
    crate::policy::files::renamed(dir, slot, was, now).map_err(RewriteError::NotWritten)?;
    edit_held(dir, (slot, launch_id), |current| {
        let sent = instructions_sent(current.as_bytes(), slot, launch_id) == Some(was);
        landed(current, (slot, launch_id), now, None, sent)
    })
}

/// Drop every open claim of launch `launch_id`, for a start that ALREADY HOLDS
/// [`lock`] and just took the seat: a claim made since it stamped its texts
/// looked at the start before it, whose watchdog no longer owns it.
///
/// # Errors
///
/// As [`publish_locked`].
pub(crate) fn drop_claims_held(
    dir: &Path,
    slot: &str,
    launch_id: &str,
) -> Result<(), RewriteError> {
    let key = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    edit_held(dir, (slot, launch_id), |current| {
        without_claims(current, &key)
    })
}

/// Rewrite the meta while it names `launch_id`, for a caller that ALREADY
/// HOLDS [`lock`].
fn edit_held(
    dir: &Path,
    (slot, launch_id): (&str, &str),
    edit: impl FnOnce(&str) -> String,
) -> Result<(), RewriteError> {
    let (real, publication) =
        crate::store::binding::local(dir).map_err(RewriteError::NotWritten)?;
    let bytes = read_bytes(&real).map_err(RewriteError::NotWritten)?;
    drop(publication);
    let current = std::str::from_utf8(&bytes)
        .map_err(|why| RewriteError::NotWritten(io::Error::other(why)))?;
    if !names_launch(&bytes, slot, launch_id) {
        return Ok(());
    }
    let next = edit(current);
    if next == current {
        return Ok(());
    }
    publish_locked(dir, &next)
}

/// The row that names the render the last landed update turn of a launch
/// brought. Every start clears it.
const INSTRUCTIONS_SENT_PREFIX: &str = "instructions_sent.";

/// The fingerprint of the render that the last landed update turn brought to
/// launch `launch_id` of `slot`, read as strictly as [`instructions_held`].
#[must_use]
pub(crate) fn instructions_sent<'a>(
    meta: &'a [u8],
    slot: &str,
    launch_id: &str,
) -> Option<&'a str> {
    fingerprint_of(meta, INSTRUCTIONS_SENT_PREFIX, slot, launch_id)
}

/// What the update turns of launch `launch_id` of `slot` left in `meta`: the
/// render it holds and the one its last landed turn brought. `None` while a
/// turn is claimed and not settled, or the claims are damaged. A turn that may
/// have reached the seat changes this until the next start clears it, also when
/// its watchdog is gone by then. It is no exclusion: a watchdog from before
/// `instructions_sent` leaves nothing when its last turn brought the held
/// render again.
pub(crate) fn instructions_turns(
    meta: &[u8],
    slot: &str,
    launch_id: &str,
) -> Option<[Option<String>; 2]> {
    let settled = names_launch(meta, slot, launch_id)
        && matches!(uncertain(meta, slot, launch_id), Uncertain::Clear);
    settled.then(|| {
        [
            instructions_held(meta, slot, launch_id),
            instructions_sent(meta, slot, launch_id),
        ]
        .map(|render| render.map(str::to_owned))
    })
}

/// The meta `current` after a landed turn of `wanted`; `sent` says that the
/// turn is recorded as one.
fn landed(
    current: &str,
    (slot, launch_id): (&str, &str),
    wanted: &str,
    charter: Option<u32>,
    sent: bool,
) -> String {
    let key = format!("{INSTRUCTIONS_PREFIX}{slot}");
    let pending = format!("{INSTRUCTIONS_PENDING_PREFIX}{slot}");
    let value = format!("{launch_id}:{wanted}");
    let cleared = without_claims(&without_claims(current, &key), &pending);
    let mut next = rewritten(&cleared, &key, Some(&value));
    if sent {
        let key = format!("{INSTRUCTIONS_SENT_PREFIX}{slot}");
        next = rewritten(&without_claims(&next, &key), &key, Some(&value));
    }
    let Some(version) = charter else {
        return next;
    };
    let next = rewritten(
        &next,
        &format!("charter.{slot}"),
        Some(&version.to_string()),
    );
    let next = rewritten(&next, &format!("charter_launch.{slot}"), Some(launch_id));
    rewritten(&next, &format!("charter_pending.{slot}"), None)
}

/// The fingerprint `meta` records as handed to launch `launch_id` of `slot`:
/// the one `instructions.<slot>` claim, when the one `launch_id.<slot>` claim
/// is `launch_id` and the row names that launch and a SHA-256 in lowercase
/// hex. Claims are counted by key, bare and CR-ended ones included. Another
/// launch's row, a repeated, bare, damaged or malformed claim and no claim all
/// hold nothing.
#[must_use]
pub fn instructions_held<'a>(meta: &'a [u8], slot: &str, launch_id: &str) -> Option<&'a str> {
    fingerprint_of(meta, INSTRUCTIONS_PREFIX, slot, launch_id)
}

/// The fingerprint in the one `<prefix><slot>` claim of launch `launch_id`.
fn fingerprint_of<'a>(
    meta: &'a [u8],
    prefix: &str,
    slot: &str,
    launch_id: &str,
) -> Option<&'a str> {
    if !names_launch(meta, slot, launch_id) {
        return None;
    }
    let held = sole_claim(meta, &format!("{prefix}{slot}"))?
        .strip_prefix(format!("{launch_id}:").as_bytes())?;
    if !is_fingerprint(held) {
        return None;
    }
    std::str::from_utf8(held).ok()
}

/// The value of the one raw line that claims `key`, bare and CR-ended claims
/// counted: `None` for no claim, more than one, or a bare one.
fn sole_claim<'a>(meta: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut claims = raw_lines(meta).filter(|line| raw_key(line) == key.as_bytes());
    let line = claims.next()?;
    if claims.next().is_some() {
        return None;
    }
    line.strip_prefix(key.as_bytes())?.strip_prefix(b"=")
}

/// Record (`proved`) or drop the voice proof of launch `launch_id` in `slot`.
/// Guarded like [`set_charter`]: nothing is written unless `launch_id.<slot>`
/// is still `launch_id`, which the return says; an unchanged row writes
/// nothing.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_voice(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    proved: bool,
) -> Result<bool, RewriteError> {
    let key = format!("{VOICE_PREFIX}{slot}");
    charter_rewrite(dir, slot, launch_id, |current| {
        rewritten(current, &key, proved.then_some(launch_id))
    })
}

/// Record (`Some`) or drop the chat style proof of launch `launch_id` in
/// `slot`. Guarded like [`set_voice`]; every earlier claim on the row goes.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock, read, write, sync or rename
/// failed.
pub(crate) fn set_chat_style(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    row: Option<&str>,
) -> Result<bool, RewriteError> {
    let key = format!("{CHAT_STYLE_PREFIX}{slot}");
    charter_rewrite(dir, slot, launch_id, |current| {
        let cleared = without_claims(current, &key);
        match row {
            Some(row) => rewritten(&cleared, &key, Some(row)),
            None => cleared,
        }
    })
}

/// One guarded charter write: `edit` runs only while `launch_id.<slot>` is
/// still `launch_id`, and an unchanged text writes nothing.
fn charter_rewrite(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    edit: impl FnOnce(&str) -> String,
) -> Result<bool, RewriteError> {
    charter_rewrite_then(dir, slot, launch_id, edit, || {})
}

/// [`charter_rewrite`] that runs `after` last in the same hold.
fn charter_rewrite_then(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    edit: impl FnOnce(&str) -> String,
    after: impl FnOnce(),
) -> Result<bool, RewriteError> {
    let held = std::cell::Cell::new(false);
    let guarded = |current: &str| {
        let recorded = sole_value(current.as_bytes(), &format!("launch_id.{slot}"));
        if launch_id.is_empty() || recorded != Some(launch_id.as_bytes()) {
            return None;
        }
        held.set(true);
        let next = edit(current);
        (next != current).then_some(next)
    };
    rewrite_held(dir, guarded, |_| Ok(()), after)?;
    Ok(held.get())
}

/// Publish a config-home row and its optional implicit-HOME base in one
/// replacement. No reader can observe an implicit store without its base.
pub(crate) fn record_config_home(
    dir: &Path,
    slot: &str,
    value: &str,
    base: Option<&str>,
) -> Result<(), RewriteError> {
    let home_key = format!("{CONFIG_HOME_PREFIX}{slot}");
    let base_key = format!("{CONFIG_HOME_BASE_PREFIX}{slot}");
    rewrite_rows(dir, &[(&home_key, Some(value)), (&base_key, base)])
}

/// Record what a resume FALLBACK decided, as ONE atomic, guarded replacement:
/// the predecessor list gains the passed-over conversation (when usable) and
/// `harness_session.<slot>` becomes the fresh conversation's id — the `minted`
/// id for a launch-id tool, `pending` otherwise. No reader sees the new row
/// without the predecessor that explains it.
///
/// The compare-and-swap guard is the shape `capture::commit_inner` uses, plus
/// the conversation itself: under the meta lock, the slot must still name
/// `agent`, still hold `tool`, its `launch_id.<slot>` must still be
/// `launch_id`, AND `harness_session.<slot>` must still be `read_id` — the
/// row `_run` composed from. A guard miss means another writer moved the seat
/// under the compose, so the mint names nothing and the caller launches
/// unnamed instead.
///
/// A capture tool's fallback also republishes `capture_floor.<slot>` with the
/// fallback moment, in that SAME replacement. Transition-only — an
/// already-`pending` row keeps its floor — and only where the slot's own
/// recorded binary says a capture is needed.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the mint is not well-formed, the guard
/// does not hold, or the lock, read, write, sync or rename failed.
pub(crate) fn record_fallback_fresh(
    dir: &Path,
    slot: &str,
    agent: &str,
    tool: crate::tool::ToolKind,
    launch_id: &str,
    read_id: &str,
    minted: Option<&str>,
) -> Result<(), RewriteError> {
    let seat = Fallback {
        slot,
        agent,
        tool,
        launch_id,
        read_id,
        minted,
    };
    fallback_fresh(dir, &seat, None).0
}

/// [`record_fallback_fresh`] that also drops the seat's effort record in the
/// SAME replacement — only when `proof` still holds and `line` was journaled
/// first. A proof miss or a failed append still publishes the fallback and
/// keeps the record; a fallback guard miss writes nothing.
#[allow(
    clippy::too_many_arguments,
    reason = "record_fallback_fresh's seven guard facts plus the proof and its record"
)]
pub(crate) fn record_fallback_fresh_discarding(
    dir: &Path,
    slot: &str,
    agent: &str,
    tool: crate::tool::ToolKind,
    launch_id: &str,
    read_id: &str,
    minted: Option<&str>,
    proof: &EffortProof<'_>,
    line: &str,
) -> (Result<(), RewriteError>, Discard) {
    let seat = Fallback {
        slot,
        agent,
        tool,
        launch_id,
        read_id,
        minted,
    };
    fallback_fresh(dir, &seat, Some((proof, line)))
}

/// The ONE fallback replacement. Without `effort` the [`Discard`] is
/// meaningless and dropped.
fn fallback_fresh(
    dir: &Path,
    seat: &Fallback<'_>,
    effort: Option<(&EffortProof<'_>, &str)>,
) -> (Result<(), RewriteError>, Discard) {
    let Fallback {
        slot,
        agent,
        tool,
        launch_id,
        read_id,
        minted,
    } = *seat;
    let refused = |why: &str| {
        let why = io::Error::new(io::ErrorKind::InvalidInput, why.to_owned());
        (Err(RewriteError::NotWritten(why)), Discard::Moved)
    };
    if minted.is_some_and(|id| !crate::archive::is_canonical_uuid(id)) {
        return refused("the fresh conversation id is not well-formed");
    }
    let path = crate::store::open(dir).meta_path();
    let held = crate::store::lock(
        &crate::store::open(dir).meta_lock(),
        crate::store::LOCK_WAIT,
    );
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the meta read, for its guarded rewrite — see clippy.toml"
    )]
    let read = held.and_then(|held| Ok((held, fs::read_to_string(&path)?)));
    let (_held, current) = match read {
        Ok(read) => read,
        Err(why) => {
            let said = Discard::NotJournaled(why.to_string());
            return (Err(RewriteError::NotWritten(why)), said);
        }
    };
    let parsed = Meta::parse(&current);
    let Some(entry) = parsed.roster().iter().find(|entry| entry.slot == slot) else {
        return refused("the slot is no longer seated");
    };
    if entry.name != agent
        || crate::tool::ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or_default())
            != tool
    {
        return refused("the slot moved to another seat");
    }
    // The launch arm is commit_inner's rule, including absent == absent: a
    // seat that predates launch ids still records its fallback.
    let launch_key = format!("launch_id.{slot}");
    let first_launch = first_value(current.as_bytes(), &launch_key);
    let sole_launch = sole_value(current.as_bytes(), &launch_key);
    if first_launch.is_some() && sole_launch.is_none() {
        return refused("the seat records two launch ids");
    }
    let recorded_launch = sole_launch
        .map(String::from_utf8_lossy)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default();
    if recorded_launch != launch_id {
        return refused("the seat was re-created after the compose");
    }
    let session_key = format!("{HARNESS_SESSION_PREFIX}{slot}");
    // An absent row reads as the empty string, exactly as `_run` read it.
    if first_value(current.as_bytes(), &session_key).unwrap_or_default() != read_id.as_bytes() {
        return refused("the conversation moved under the compose");
    }
    // A resume fallback never crosses tools, so the conversation it passes
    // over belongs to the slot's own recorded binary.
    let binary = entry.binary.as_deref().unwrap_or_default();
    let mut next = current.clone();
    if let Some(list) = prior_with(&parsed.harness_session_prior(slot), read_id, binary) {
        next = rewritten(
            &next,
            &format!("{HARNESS_SESSION_PRIOR_PREFIX}{slot}"),
            Some(&list),
        );
    }
    let transitioned = read_id.as_bytes() != crate::launch::PENDING.as_bytes();
    let current_id = minted.unwrap_or(crate::launch::PENDING);
    next = rewritten(&next, &session_key, Some(current_id));
    if transitioned
        && crate::tool::ToolKind::from_binary_name(binary)
            .adapter()
            .capture
            .is_needed()
    {
        next = rewritten(
            &next,
            &format!("capture_floor.{slot}"),
            Some(&crate::time::Timestamp::now().epoch().to_string()),
        );
    }
    let mut discard = Discard::Moved;
    if let Some((proof, line)) = effort {
        discard = journal_discard(dir, current.as_bytes(), proof, line);
        if matches!(discard, Discard::Done) {
            next = String::from_utf8_lossy(&without_effort(next.as_bytes(), slot)).into_owned();
        }
    }
    if next == current {
        return (Ok(()), discard);
    }
    let published = publish_bytes(dir, &path, next.as_bytes());
    if let (Err(why), Discard::Done) = (&published, &discard) {
        discard = discard_error(why);
    }
    (published, discard)
}

/// The [`Discard`] a failed publication after a good append is.
pub(crate) fn discard_error(why: &RewriteError) -> Discard {
    match why {
        RewriteError::NotWritten(cause) => Discard::NotPublished(cause.to_string()),
        RewriteError::Unknown(cause) => Discard::Unsynced(cause.to_string()),
    }
}

/// Whether `current` still holds exactly the seat and the rows `proof` read:
/// one canonical `session_id`, one `seat.<slot>`, one `agent_bin.<slot>` of
/// that tool, one `launch_id.<slot>`, and the same raw effort lines.
fn effort_proof_holds(current: &[u8], proof: &EffortProof<'_>) -> bool {
    let sole = |key: String| sole_value(current, &key);
    let text = |value: &[u8]| String::from_utf8_lossy(value).into_owned();
    let session_id =
        sole("session_id".to_owned()).map(|row| crate::archive::canonical_uuid(&text(row)));
    let tool = sole(format!("{ROSTER_BIN_PREFIX}{}", proof.slot))
        .map(|row| crate::tool::ToolKind::from_binary_name(&text(row)));
    let rows: Vec<&[u8]> = proof.rows.iter().map(Vec::as_slice).collect();
    !proof.session_id.is_empty()
        && session_id.as_deref() == Some(proof.session_id)
        && sole(format!("{SEAT_PREFIX}{}", proof.slot)) == Some(proof.agent.as_bytes())
        && tool == Some(proof.tool)
        && sole(format!("{LAUNCH_ID_PREFIX}{}", proof.slot)) == Some(proof.launch_id.as_bytes())
        && effort_claims(current, proof.slot) == rows
}

/// `bytes` without any `effort.<slot>` line; every other line byte for byte.
fn without_effort(bytes: &[u8], slot: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for line in raw_lines(bytes).filter(|line| !claims_effort(line, slot)) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

/// The journal half of a discard, inside the caller's hold of `meta.lock`:
/// `Done` once `line` is journaled against a `current` that still proves
/// `proof`; nothing is written otherwise.
fn journal_discard(dir: &Path, current: &[u8], proof: &EffortProof<'_>, line: &str) -> Discard {
    if !effort_proof_holds(current, proof) {
        return Discard::Moved;
    }
    match crate::store::open(dir).append_event(&format!("{line}\n")) {
        Ok(()) => Discard::Done,
        Err(why) => Discard::NotJournaled(why.to_string()),
    }
}

/// Drop the seat's effort record as ONE owned write, under ONE hold of
/// `meta.lock`: prove `proof` still holds, journal `line`, then publish the
/// meta without the seat's raw effort lines. Nothing is published unless the
/// journal took the record first, and a stale proof writes nothing at all.
pub(crate) fn discard_effort(dir: &Path, proof: &EffortProof<'_>, line: &str) -> Discard {
    let _held = match lock(dir) {
        Ok(held) => held,
        Err(why) => return Discard::NotJournaled(why.to_string()),
    };
    let current = match read_bytes(dir) {
        Ok(current) => current,
        Err(why) => return Discard::NotJournaled(why.to_string()),
    };
    let journaled = journal_discard(dir, &current, proof, line);
    if !matches!(journaled, Discard::Done) {
        return journaled;
    }
    let next = without_effort(&current, proof.slot);
    if next == current {
        return Discard::Done;
    }
    match publish_bytes(dir, &crate::store::open(dir).meta_path(), &next) {
        Ok(()) => Discard::Done,
        Err(why) => discard_error(&why),
    }
}

/// Replace the seat's effort record with `row`, or drop it on `None`, in ONE
/// write under `meta.lock` while `proof` and the `identity` rows hold. The leg
/// journals after it.
pub(crate) fn publish_effort(
    dir: &Path,
    proof: &EffortProof<'_>,
    identity: &[Vec<u8>],
    row: Option<&str>,
) -> bool {
    let Ok(_held) = lock(dir) else {
        return false;
    };
    let Ok(current) = read_bytes(dir) else {
        return false;
    };
    if !effort_proof_holds(&current, proof) || effort_identity(&current, proof.slot) != identity {
        return false;
    }
    let mut next = without_effort(&current, proof.slot);
    if let Some(row) = row {
        next.extend_from_slice(
            format!("{}{}={row}\n", crate::effort::META_PREFIX, proof.slot).as_bytes(),
        );
    }
    publish_bytes(dir, &crate::store::open(dir).meta_path(), &next).is_ok()
}

/// The ONE locked read-modify-write the row writers share: take `meta.lock`,
/// read the document, hand it to `transform`, and publish what it returns.
/// `None` means nothing to write; an ABSENT meta is handed over as an empty
/// document and a write refused with the read's own `NotFound`.
fn rewrite_under_lock(
    dir: &Path,
    transform: impl FnOnce(&str) -> Option<String>,
) -> Result<(), RewriteError> {
    rewrite_journaled(dir, transform, |_| Ok(()))
}

/// [`rewrite_under_lock`] that runs `journal` over the current meta after
/// `transform` decided a change and before the publish, under the same hold:
/// a `journal` failure publishes nothing.
fn rewrite_journaled(
    dir: &Path,
    transform: impl FnOnce(&str) -> Option<String>,
    journal: impl FnOnce(&str) -> io::Result<()>,
) -> Result<(), RewriteError> {
    rewrite_held(dir, transform, journal, || {})
}

/// [`rewrite_journaled`] that runs `after` last, still under the lock, once
/// the meta stands as `transform` wants it: published now or unchanged.
fn rewrite_held(
    dir: &Path,
    transform: impl FnOnce(&str) -> Option<String>,
    journal: impl FnOnce(&str) -> io::Result<()>,
    after: impl FnOnce(),
) -> Result<(), RewriteError> {
    let _held = lock(dir).map_err(RewriteError::NotWritten)?;
    let (real, publication) =
        crate::store::binding::local(dir).map_err(RewriteError::NotWritten)?;
    let source = crate::store::open(&real).meta_path();
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the meta read, for its locked rewrite — see clippy.toml"
    )]
    let contents = fs::read_to_string(&source);
    drop(publication);
    let path = crate::store::open(dir).meta_path();
    let (current, absent) = match contents {
        Ok(text) => (text, None),
        Err(why) if why.kind() == io::ErrorKind::NotFound => (String::new(), Some(why)),
        Err(why) => return Err(RewriteError::NotWritten(why)),
    };
    let Some(next) = transform(&current) else {
        after();
        return Ok(());
    };
    if let Some(why) = absent {
        return Err(RewriteError::NotWritten(why));
    }
    journal(&current).map_err(RewriteError::NotWritten)?;
    publish_bytes(dir, &path, next.as_bytes())?;
    after();
    Ok(())
}

/// Publish `bytes` as the file `path` of the session `dir`, as the meta itself
/// is published, for a caller that ALREADY HOLDS [`lock`].
///
/// # Errors
///
/// The failed write, sync or rename.
pub(crate) fn publish_beside(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish_bytes(dir, path, bytes).map_err(|why| match why {
        RewriteError::NotWritten(why) | RewriteError::Unknown(why) => why,
    })
}

fn rewrite_rows(dir: &Path, rows: &[(&str, Option<&str>)]) -> Result<(), RewriteError> {
    rewrite_under_lock(dir, |current| {
        let mut next = current.to_owned();
        for (key, value) in rows {
            next = rewritten(&next, key, *value);
        }
        (next != current).then_some(next)
    })
}

/// The rows one [`ObservedEdit`] sets (`Some`) or removes (`None`); `None`
/// for [`ObservedEdit::Keep`].
fn edit_rows(slot: &str, edit: ObservedEdit) -> Option<Vec<(String, Option<String>)>> {
    let key = |prefix: &str| format!("{prefix}{slot}");
    let pair_keys = [
        OBSERVED_MODEL_PREFIX,
        OBSERVED_MODEL_PIN_PREFIX,
        OBSERVED_EFFORT_PREFIX,
        OBSERVED_EFFORT_PIN_PREFIX,
    ];
    let launched_keys = [
        LAUNCHED_PREFIX,
        LAUNCHED_MODEL_PREFIX,
        LAUNCHED_EFFORT_PREFIX,
    ];
    let set = |prefixes: &[&str], values: Vec<Option<String>>| -> Vec<_> {
        prefixes
            .iter()
            .map(|prefix| key(prefix))
            .zip(values)
            .collect()
    };
    let (mut rows, drop_launched) = match edit {
        ObservedEdit::Keep => return None,
        ObservedEdit::Retire { drop_launched } => (set(&pair_keys, vec![None; 4]), drop_launched),
        ObservedEdit::DropLaunched => (Vec::new(), true),
        ObservedEdit::Record {
            pair,
            drop_launched,
        } => {
            let (drawn, pin) = pair.effort.map_or((None, None), |(drawn, pin)| {
                (Some(drawn.word().to_owned()), Some(pin.word().to_owned()))
            });
            let values = vec![Some(pair.model), pair.model_pin, drawn, pin];
            (set(&pair_keys, values), drop_launched)
        }
        ObservedEdit::Launch(launched) => {
            let values = vec![
                Some(launched.start),
                Some(launched.model.unwrap_or_else(|| "-".to_owned())),
                Some(
                    launched
                        .effort
                        .map_or("-", crate::effort::Level::word)
                        .to_owned(),
                ),
            ];
            (set(&launched_keys, values), false)
        }
    };
    if drop_launched {
        // The start stays, for delivery and the file state; what it pinned goes, as a start
        // without a pin writes it.
        rows.extend(set(&launched_keys[1..], vec![Some("-".to_owned()); 2]));
    }
    Some(rows)
}

/// Apply ONE [`ObservedEdit`], decided from the meta as it stands under the
/// lock, as one atomic guarded rewrite: no reader meets half a record.
///
/// The compare-and-swap guard is the shape `capture::commit_inner` uses: under
/// the meta lock, the slot must still name `agent`, still hold `tool`, and its
/// `launch_id.<slot>` must still be `launch_id`. A slot re-created by a later
/// spawn or resume therefore cannot inherit the old seat's observation.
///
/// A write that would not change the meta is a no-op, so an observer may call
/// this every cycle.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the rows are not well-formed, the guard
/// does not hold, or the lock, read, write, sync or rename failed.
pub(crate) fn rewrite_observed(
    dir: &Path,
    slot: &str,
    agent: &str,
    tool: crate::tool::ToolKind,
    launch_id: &str,
    decide: impl FnOnce(&[u8]) -> ObservedEdit,
) -> Result<(), RewriteError> {
    let refused = |why: &str| {
        RewriteError::NotWritten(io::Error::new(io::ErrorKind::InvalidInput, why.to_owned()))
    };
    if launch_id.is_empty() {
        return Err(refused("the seat records no launch id to guard the write"));
    }
    let _held = lock(dir).map_err(RewriteError::NotWritten)?;
    let (real, publication) =
        crate::store::binding::local(dir).map_err(RewriteError::NotWritten)?;
    let path = crate::store::open(&real).meta_path();
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the meta read, for its guarded rewrite — see clippy.toml"
    )]
    let current = fs::read_to_string(&path).map_err(RewriteError::NotWritten)?;
    drop(publication);
    let parsed = Meta::parse(&current);
    let Some(entry) = parsed.roster().iter().find(|entry| entry.slot == slot) else {
        return Err(refused("the slot is no longer seated"));
    };
    if entry.name != agent
        || crate::tool::ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or_default())
            != tool
    {
        return Err(refused("the slot moved to another seat"));
    }
    let launch_key = format!("launch_id.{slot}");
    let recorded_launch = sole_value(current.as_bytes(), &launch_key).map(String::from_utf8_lossy);
    if recorded_launch.as_deref() != Some(launch_id) {
        return Err(refused("the seat was re-created after the observation"));
    }
    let Some(rows) = edit_rows(slot, decide(current.as_bytes())) else {
        return Ok(());
    };
    if rows.iter().any(|(_, value)| {
        value
            .as_deref()
            .is_some_and(|value| !is_observed_row_value(value))
    }) {
        return Err(refused("the observed model rows are not well-formed"));
    }
    let mut next = current.clone();
    for (key, value) in &rows {
        // A sole `key=` row is rewritten IN PLACE, so a start never reorders
        // the meta; every other claim — a repeat, a bare or CR-ended key — is
        // removed first and replaced by ONE.
        let claims = raw_lines(next.as_bytes()).filter(|line| raw_key(line) == key.as_bytes());
        let in_place = matches!(claims.collect::<Vec<_>>().as_slice(), [line]
            if line.starts_with(format!("{key}=").as_bytes()));
        if value.is_none() || !in_place {
            next = next
                .split_inclusive('\n')
                .filter(|line| raw_key(line.trim_end_matches('\n').as_bytes()) != key.as_bytes())
                .collect();
        }
        if value.is_some() {
            next = rewritten(&next, key, value.as_deref());
        }
    }
    if next == current {
        return Ok(());
    }
    publish_bytes(dir, &path, next.as_bytes())
}

/// Backfill the proven socket spelling for a legacy meta that predates the
/// typed server pair, publishing both rows in one atomic replacement.
///
/// This is deliberately narrower than a general selector writer: the only
/// permitted caller has already asked the historical server for its own
/// absolute socket path. A malformed path is rejected before the meta lock is
/// taken, and no intermediate one-row document is ever visible.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when `socket` is not an absolute, single-line
/// path, when the lock or meta read fails, or when publication does not become
/// visible. [`RewriteError::Unknown`] when the replacement became visible but
/// the directory sync failed.
pub fn backfill_server_socket(dir: &Path, socket: &str) -> Result<(), RewriteError> {
    if !Path::new(socket).is_absolute() || socket.contains(['\n', '\r']) {
        return Err(RewriteError::NotWritten(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the proven tmux socket path must be absolute and single-line",
        )));
    }
    let path = crate::store::open(dir).meta_path();
    let _held = crate::store::lock(
        &crate::store::open(dir).meta_lock(),
        crate::store::LOCK_WAIT,
    )
    .map_err(RewriteError::NotWritten)?;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the legacy meta read, for its locked atomic server-pair backfill — see clippy.toml"
    )]
    let current = fs::read_to_string(&path).map_err(RewriteError::NotWritten)?;
    if Meta::parse(&current).server_selector() != ServerSelector::Missing {
        return Err(RewriteError::NotWritten(io::Error::new(
            io::ErrorKind::InvalidData,
            "legacy tmux server backfill requires metadata with no server pair",
        )));
    }
    let with_kind = rewritten(&current, SERVER_KIND_KEY, Some("socket"));
    let next = rewritten(&with_kind, SERVER_KEY, Some(socket));
    publish_bytes(dir, &path, next.as_bytes())
}

/// The whole INITIAL meta, published as one document under the meta lock — the
/// core side of `_meta-init`.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock is not acquired, a meta already
/// exists, or any write/sync/rename fails; [`RewriteError::Unknown`] when the
/// rename returned but the directory sync did not.
pub fn init(dir: &Path, content: &str) -> Result<(), RewriteError> {
    let path = crate::store::open(dir).meta_path();
    let _held = crate::store::lock(
        &crate::store::open(dir).meta_lock(),
        crate::store::LOCK_WAIT,
    )
    .map_err(RewriteError::NotWritten)?;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: init must not clobber a live meta, so it lstats the target (never following) before publishing — see clippy.toml"
    )]
    let existing = std::fs::symlink_metadata(&path);
    match existing {
        Ok(_) => {
            return Err(RewriteError::NotWritten(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "meta already exists — init publishes the first meta only",
            )));
        }
        Err(why) if why.kind() == io::ErrorKind::NotFound => {}
        Err(why) => return Err(RewriteError::NotWritten(why)),
    }
    publish_bytes(dir, &path, content.as_bytes())
}

/// The whole meta, published OVER whatever is there — [`init`]'s sibling for a
/// caller that MEANS to replace an existing document.
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when the lock is not acquired or any write,
/// sync or rename fails; [`RewriteError::Unknown`] when the rename returned but
/// the directory sync did not.
pub fn replace(dir: &Path, content: &str) -> Result<(), RewriteError> {
    let path = crate::store::open(dir).meta_path();
    let _held = crate::store::lock(
        &crate::store::open(dir).meta_lock(),
        crate::store::LOCK_WAIT,
    )
    .map_err(RewriteError::NotWritten)?;
    publish_bytes(dir, &path, content.as_bytes())
}

/// Take the `meta.lock` beside `dir`'s meta — the same lock [`rewrite`],
/// [`init`] and [`replace`] take for themselves — and hold it until the
/// returned handle is dropped.
///
/// # Errors
///
/// The underlying [`io::Error`] — the lock not acquired within
/// [`crate::store::LOCK_WAIT`], or the lock file not openable.
pub fn lock(dir: &Path) -> io::Result<fs::File> {
    crate::store::binding::watch_lock(
        &crate::store::open(dir).meta_lock(),
        crate::store::LOCK_WAIT,
    )
}

/// Publish `content` as the whole meta, for a caller that ALREADY HOLDS
/// [`lock`].
///
/// # Errors
///
/// [`RewriteError::NotWritten`] when any write, sync or rename fails;
/// [`RewriteError::Unknown`] when the rename returned but the directory sync
/// did not.
pub fn publish_locked(dir: &Path, content: &str) -> Result<(), RewriteError> {
    publish_bytes(
        dir,
        &crate::store::open(dir).meta_path(),
        content.as_bytes(),
    )
}

/// Stage `bytes` to a per-process temp beside `path`, fsync it, rename it over
/// `path`, then fsync the directory so the entry is durable.
fn publish_bytes(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), RewriteError> {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // A watch pins both the session record and its neighbours. Other
    // beside-writers may already own publication and must never re-enter it.
    let (real, publication) = if path == dir.join(FILE) {
        let (real, held) =
            crate::store::binding::replacement(dir, bytes).map_err(RewriteError::NotWritten)?;
        (real, Some(held))
    } else if crate::store::binding::watching() {
        crate::store::binding::local(dir).map_err(RewriteError::NotWritten)?
    } else {
        (dir.to_owned(), None)
    };
    let dir = real.as_path();
    let destination;
    let path = if publication.is_some() {
        destination = dir.join(path.file_name().ok_or_else(|| {
            RewriteError::NotWritten(io::Error::other("missing publication name"))
        })?);
        destination.as_path()
    } else {
        path
    };
    let temp = dir.join(format!(
        "{FILE}.tmp.{}.{}",
        std::process::id(),
        NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let staged = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if staged.is_err() {
        let _ = fs::remove_file(&temp);
    }
    staged.map_err(RewriteError::NotWritten)?;
    // Visible now.
    fs::OpenOptions::new()
        .read(true)
        .open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(RewriteError::Unknown)
}
