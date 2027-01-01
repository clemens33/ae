//! The proof and debt files on disk. Every function here runs while its caller
//! holds `meta.lock`, except the plain reads of a display.

use super::{
    Binding, DUE_PREFIX, Due, Found, MAX_BYTES, PENDING, PROOF_PREFIX, Proof, TURN_LOCK_PREFIX,
    TURN_LOCK_SUFFIX, TURN_STAMP,
};
use crate::store::SourceRead;
use std::io;
use std::path::{Path, PathBuf};

/// One read of a proof file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "read once for each seat and matched at once; boxing the proof buys nothing"
)]
pub(crate) enum OnDisk {
    Absent,
    /// A regular file outside the grammar: it proves nothing, whoever reads it.
    Damaged,
    /// No regular file, or one that cannot be read: what stands there is
    /// unknown, so nobody may rely on a write to it.
    Blocked(String),
    Proof(Proof),
}

impl OnDisk {
    pub(crate) const fn found(&self) -> Found<'_> {
        match self {
            Self::Absent => Found::Absent,
            Self::Damaged | Self::Blocked(_) => Found::Damaged,
            Self::Proof(proof) => Found::Proof(proof),
        }
    }
}

pub(crate) fn proof_path(dir: &Path, slot: &str) -> PathBuf {
    dir.join(format!("{PROOF_PREFIX}{slot}"))
}

pub(crate) fn due_path(dir: &Path, slot: &str) -> PathBuf {
    dir.join(format!("{DUE_PREFIX}{slot}"))
}

/// Take the lock that every instructions turn to the seat in `slot` holds from
/// before its exposure to its settlement, or fail at once. A refresh holds it
/// from before its stop until it has published its proof.
///
/// # Errors
///
/// Another holder, or a lock file that cannot be used.
pub(crate) fn turn_lock(dir: &Path, slot: &str) -> io::Result<std::fs::File> {
    crate::store::binding::watch_lock(
        &dir.join(format!("{TURN_LOCK_PREFIX}{slot}{TURN_LOCK_SUFFIX}")),
        std::time::Duration::ZERO,
    )
}

/// Say that the watchdog `process` (`<pid>:<identity>`) of the session at `dir`
/// takes [`turn_lock`]s.
///
/// # Errors
///
/// The failed write.
pub(crate) fn stamp_turn_locks(dir: &Path, process: &str) -> io::Result<()> {
    crate::store::publish_private(&dir.join(TURN_STAMP), format!("{process}\n").as_bytes())
}

/// Whether the newest [`stamp_turn_locks`] of `dir` was by exactly `process`.
pub(crate) fn takes_turn_locks(dir: &Path, process: &str) -> bool {
    matches!(
        crate::store::read_nofollow_capped(&dir.join(TURN_STAMP), 256),
        Ok(SourceRead::Ready(bytes)) if bytes == format!("{process}\n").as_bytes()
    )
}

/// One read of a debt file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DueOnDisk {
    Absent,
    /// Damaged, from the future or no regular file: it tells no first sight.
    Unusable,
    Due(Due),
}

impl DueOnDisk {
    pub(crate) fn due(self) -> Option<Due> {
        match self {
            Self::Due(due) => Some(due),
            Self::Absent | Self::Unusable => None,
        }
    }
}

/// Read the debt of `slot` at `now`.
pub(crate) fn read_due(dir: &Path, slot: &str, now: i64) -> DueOnDisk {
    let cap = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
    match crate::store::read_nofollow_capped(&due_path(dir, slot), cap) {
        Ok(SourceRead::Absent) => DueOnDisk::Absent,
        Ok(SourceRead::Ready(bytes)) => {
            Due::parse(&bytes, now).map_or(DueOnDisk::Unusable, DueOnDisk::Due)
        }
        _ => DueOnDisk::Unusable,
    }
}

/// The first sight of `seat`'s debt in `slot`, when the watchdog recorded one
/// for this very session and seat.
pub(crate) fn owed_since(
    dir: &Path,
    (session_id, slot, seat): (&str, &str, &str),
    now: i64,
) -> Option<Due> {
    read_due(dir, slot, now)
        .due()
        .filter(|due| due.session_id == session_id && due.seat == seat)
}

/// Every slot of `dir` that has a debt file. A directory that cannot be listed
/// names none: a file that stays is read for no seat.
pub(crate) fn due_slots(dir: &Path) -> Vec<String> {
    let mut slots: Vec<String> = crate::archive::read_entries(dir)
        .unwrap_or_default()
        .iter()
        .filter_map(|path| path.file_name()?.to_str()?.strip_prefix(DUE_PREFIX))
        .filter(|slot| crate::archive::valid_slot(slot))
        .map(str::to_owned)
        .collect();
    slots.sort_unstable();
    slots
}

/// The seats of the session at `dir`, recorded in `meta`, that owe a debt old
/// enough to be told, in roster order, as `(slot, seat, class)`.
pub(crate) fn told_debts(
    dir: &Path,
    meta: &crate::meta::Meta,
    now: i64,
) -> Vec<(String, String, super::Class)> {
    let Some(session_id) = meta.session_id() else {
        return Vec::new();
    };
    meta.roster()
        .iter()
        .filter_map(|seat| {
            let due = owed_since(dir, (session_id, &seat.slot, &seat.name), now)?;
            super::Age::Seen(now - due.since)
                .is_told()
                .then(|| (seat.slot.clone(), seat.name.clone(), due.class))
        })
        .collect()
}

/// The binding of `slot` as `meta` records it and `process`
/// (`<pid>:<identity>`) runs it: the ONE reading a start writes and every
/// reader compares. `None` when the meta names no single launch of a whole
/// seat.
pub(crate) fn binding_of(meta: &[u8], slot: &str, process: &str) -> Option<Binding> {
    let launch = std::str::from_utf8(crate::meta::sole_value(meta, &format!("launch_id.{slot}"))?)
        .ok()
        .filter(|launch| !launch.is_empty())?;
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(meta));
    let entry = parsed.roster().iter().find(|entry| entry.slot == slot)?;
    let binary = entry.binary.as_deref().filter(|name| !name.is_empty())?;
    Some(Binding {
        session_id: parsed.session_id().filter(|id| !id.is_empty())?.to_owned(),
        seat: entry.name.clone(),
        tool: crate::tool::ToolKind::from_binary_name(binary)
            .as_str()
            .to_owned(),
        store: store_of(&entry.config_home),
        launch_id: launch.to_owned(),
        start: format!("{slot}:{launch}:{process}"),
        conversation: entry
            .harness_session
            .clone()
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| PENDING.to_owned()),
    })
}

/// The store a binding names: empty for a record that proves no path.
pub(crate) fn store_of(home: &crate::meta::RecordedConfigHome) -> String {
    match home {
        crate::meta::RecordedConfigHome::Path(_) | crate::meta::RecordedConfigHome::Implicit(_) => {
            home.record_value().unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// Read the proof of `slot`.
pub(crate) fn read_proof(dir: &Path, slot: &str) -> OnDisk {
    let cap = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
    match crate::store::read_nofollow_capped(&proof_path(dir, slot), cap) {
        Ok(SourceRead::Absent) => OnDisk::Absent,
        Ok(SourceRead::Ready(bytes)) => Proof::parse(&bytes).map_or(OnDisk::Damaged, OnDisk::Proof),
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => OnDisk::Blocked(why),
        Err(crate::store::Oversized) => OnDisk::Damaged,
    }
}

/// The start the proof of `slot` names now, `None` without a readable proof.
pub(crate) fn proved_start(dir: &Path, slot: &str) -> Option<String> {
    match read_proof(dir, slot) {
        OnDisk::Proof(proof) => Some(proof.binding.start),
        _ => None,
    }
}

/// Publish `proof` as the file of `slot`.
///
/// # Errors
///
/// A value the grammar cannot hold, or the failed write.
pub(crate) fn write_proof(dir: &Path, slot: &str, proof: &Proof) -> io::Result<()> {
    let text = proof
        .render()
        .ok_or_else(|| io::Error::other("a value of the proof has no place in its grammar"))?;
    crate::meta::publish_beside(dir, &proof_path(dir, slot), text.as_bytes())
}

/// Change the proof of `slot`, when there is one. No proof and a damaged one
/// have no origin a reader could trust, so there is nothing to keep true.
///
/// # Errors
///
/// A file that cannot be read as a file, or a failed write.
fn change(dir: &Path, slot: &str, edit: impl FnOnce(&mut Proof)) -> io::Result<()> {
    let (real, publication) = crate::store::binding::local(dir)?;
    let before = match read_proof(&real, slot) {
        OnDisk::Absent | OnDisk::Damaged => return Ok(()),
        OnDisk::Blocked(why) => return Err(io::Error::other(why)),
        OnDisk::Proof(proof) => proof,
    };
    drop(publication);
    let mut after = before.clone();
    edit(&mut after);
    if after == before {
        return Ok(());
    }
    write_proof(dir, slot, &after)
}

/// Bind conversation `id`, which a capture for process `start` found.
///
/// # Errors
///
/// [`change`]'s: the proof then names another conversation than the meta.
pub(crate) fn captured(dir: &Path, slot: &str, start: &str, id: &str) -> io::Result<()> {
    change(dir, slot, |proof| {
        proof.captured(start, id);
    })
}

/// Name the origin `was` by `now`: a rename changed nothing else in that text.
pub(crate) fn renamed(dir: &Path, slot: &str, was: &str, now: &str) -> io::Result<()> {
    change(dir, slot, |proof| {
        if proof.origin.as_deref() == Some(was) {
            proof.origin = Some(now.to_owned());
            proof.drop_entry(now, &super::Holder::Resume);
        }
    })
}

/// Name `render` as possibly seen BEFORE `attempt` takes its claim.
///
/// # Errors
///
/// [`change`]'s: the caller then takes no claim and pastes nothing.
pub(crate) fn expose(dir: &Path, slot: &str, render: &str, attempt: &str) -> io::Result<()> {
    change(dir, slot, |proof| proof.attempt(render, attempt))
}

/// Take back what `attempt` exposed, after its claim is released.
///
/// # Errors
///
/// [`change`]'s: the exposure then stays, which never reads as current.
pub(crate) fn refused(dir: &Path, slot: &str, render: &str, attempt: &str) -> io::Result<()> {
    change(dir, slot, |proof| proof.refused(render, attempt))
}

/// Keep `render` for good in the proof that stands now, which can be a later
/// start's: a paste that may have happened reached whichever start ran.
///
/// # Errors
///
/// [`change`]'s: a proof that does not keep `render` then goes.
pub(crate) fn possibly_pasted(dir: &Path, slot: &str, render: &str) -> io::Result<()> {
    let kept = change(dir, slot, |proof| {
        proof.possibly_pasted(render);
    });
    kept_or_gone(dir, slot, render, kept)
}

/// After the failed write `kept`, remove a proof that does not keep `render`
/// for good: it could read as current, now or once an open turn or a failed exec
/// takes its own entry back, for a conversation that may have seen it. A file
/// that cannot be read now goes too, because it may be read again later.
fn kept_or_gone(dir: &Path, slot: &str, render: &str, kept: io::Result<()>) -> io::Result<()> {
    let hides = |found| match found {
        OnDisk::Proof(proof) => !proof.keeps(render),
        OnDisk::Blocked(_) => true,
        // Neither has an origin a reader could trust.
        OnDisk::Absent | OnDisk::Damaged => false,
    };
    if kept.is_err() && hides(read_proof(dir, slot)) {
        remove_proof(dir, slot)?;
    }
    kept
}

/// Remove the proof of `slot`, which then reads as not proved.
///
/// # Errors
///
/// The failed removal of a file that is there.
pub(crate) fn remove_proof(dir: &Path, slot: &str) -> io::Result<()> {
    let (real, _publication) = crate::store::binding::local(dir)?;
    match std::fs::remove_file(proof_path(&real, slot)) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => Err(why),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "each case owns a private session directory"
)]
mod tests {
    use super::super::{Channel, Class, Handed, Now, Verdict, verdict};
    use super::*;
    use crate::meta::{
        claim_exposed, instructions_owed, instructions_unsettled, release_exposed, settle_pasted,
    };
    use std::fs;

    const SLOT: &str = "worker.0";
    const LAUNCH: &str = "tok";
    const S1: &str = "worker.0:tok:11:MonDec2210";
    const S2: &str = "worker.0:tok:22:MonDec2211";
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    /// A session whose seat runs as [`S1`] with a fresh proof of [`A`].
    struct Seat(PathBuf);

    impl Seat {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-policy-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a session directory");
            fs::write(
                dir.join("meta"),
                format!("session=S\nlaunch_id.{SLOT}={LAUNCH}\ninstructions.{SLOT}={LAUNCH}:{A}\n"),
            )
            .expect("a meta");
            let seat = Self(dir);
            seat.starts(&Proof::fresh(binding(S1), handed(A)));
            seat
        }

        fn starts(&self, proof: &Proof) {
            write_proof(&self.0, SLOT, proof).expect("a proof is written");
        }

        fn claim(&self, wanted: &str, attempt: &str) -> bool {
            let start = proved_start(&self.0, SLOT);
            let owner = (attempt, start.as_deref());
            claim_exposed(&self.0, (SLOT, LAUNCH), wanted, owner).expect("the claim is decided")
        }

        fn pasted(&self, start: &str, wanted: &str, landed: bool) {
            settle_pasted(&self.0, (SLOT, LAUNCH), wanted, Some(start), landed)
                .expect("the turn settles")
                .expect("its exposure is kept");
        }

        fn release(&self, wanted: &str, attempt: &str) {
            release_exposed(&self.0, (SLOT, LAUNCH), wanted, (attempt, Some(S1)))
                .expect("the claim is released")
                .expect("the exposure is settled");
        }

        fn meta(&self) -> Vec<u8> {
            fs::read(self.0.join("meta")).expect("the meta")
        }

        /// What a reader says of the seat as process `start` while its render
        /// is `render`.
        fn reads(&self, start: &str, render: &str) -> Verdict {
            verdict(
                read_proof(&self.0, SLOT).found(),
                &Now {
                    binding: Some(binding(start)),
                    live: Some(true),
                    channel: Channel::Measured,
                    render: Ok(render.to_owned()),
                    spend: None,
                    worker: false,
                },
            )
        }
    }

    #[test]
    fn one_holder_has_a_seats_turns_and_only_that_seats() {
        let seat = Seat::new("turns");
        let held = turn_lock(&seat.0, SLOT).expect("nobody holds it");
        assert!(turn_lock(&seat.0, SLOT).is_err(), "it fails at once");
        assert!(turn_lock(&seat.0, "main").is_ok(), "another seat is free");
        drop(held);
        assert!(turn_lock(&seat.0, SLOT).is_ok());
    }

    #[test]
    fn a_stamp_speaks_only_for_the_process_that_wrote_it() {
        let seat = Seat::new("stamp");
        let takes = |process: &str| takes_turn_locks(&seat.0, process);
        assert!(!takes("11:MonDec2210"), "an older ae writes none");
        stamp_turn_locks(&seat.0, "11:MonDec2210").expect("the stamp");
        assert!(takes("11:MonDec2210"));
        assert!(!takes("11:MonDec2211"), "the pid came back");
        assert!(!takes("12:MonDec2210"));
        stamp_turn_locks(&seat.0, "12:MonDec2211").expect("the next stamp");
        assert!(!takes("11:MonDec2210"));
        fs::write(seat.0.join(super::super::TURN_STAMP), "12:MonDec2211").expect("damage");
        assert!(!takes("12:MonDec2211"), "a cut stamp is none");
    }

    impl Drop for Seat {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn binding(start: &str) -> Binding {
        Binding {
            session_id: "sid".to_owned(),
            seat: "colead".to_owned(),
            tool: "codex".to_owned(),
            store: "/home/x/.codex".to_owned(),
            launch_id: LAUNCH.to_owned(),
            start: start.to_owned(),
            conversation: "c1".to_owned(),
        }
    }

    fn handed(render: &str) -> Handed {
        Handed {
            render: Some(render.to_owned()),
            spend: None,
        }
    }

    #[test]
    fn a_losing_attempt_frees_nothing_and_a_refused_winner_frees_its_own() {
        let seat = Seat::new("compete");
        assert_eq!(seat.reads(S1, A), Verdict::Current);
        assert!(seat.claim(B, "w1"));
        assert!(!seat.claim(B, "w2"), "one claim per render");
        release_exposed(&seat.0, (SLOT, "another-launch"), B, ("w2", Some(S1)))
            .expect("nothing to release")
            .expect("nothing to settle");
        assert_eq!(seat.reads(S1, A), Verdict::Stale);
        seat.pasted(S1, B, false);
        seat.release(B, "w1");
        assert_eq!(seat.reads(S1, A), Verdict::Stale, "it may have been pasted");

        let alone = Seat::new("alone");
        assert!(alone.claim(B, "w1"));
        alone.release(B, "w1");
        assert_eq!(alone.reads(S1, A), Verdict::Current);
        assert!(instructions_owed(&alone.meta(), SLOT, LAUNCH, B));
    }

    #[test]
    fn an_exposure_whose_claim_never_came_outlives_every_other_attempt() {
        let seat = Seat::new("exposed-only");
        expose(&seat.0, SLOT, B, "w1").expect("the exposure before the crash");
        assert!(!instructions_unsettled(&seat.meta(), SLOT, LAUNCH, B));
        assert!(seat.claim(B, "w2"), "the turn is still owed");
        seat.release(B, "w2");
        assert_eq!(seat.reads(S1, A), Verdict::Stale);
    }

    #[test]
    fn a_claim_never_settled_is_not_repeated_and_a_later_turn_does_not_clear_it() {
        let seat = Seat::new("unsettled");
        assert!(seat.claim(B, "w1"));
        assert!(!seat.claim(B, "w2"), "no second paste of the same render");
        assert_eq!(seat.reads(S1, A), Verdict::Stale);
        assert!(seat.claim(C, "w2"));
        seat.pasted(S1, C, true);
        for render in [A, B, C] {
            assert_eq!(seat.reads(S1, render), Verdict::Stale);
        }
        let text = fs::read_to_string(proof_path(&seat.0, SLOT)).expect("the proof");
        assert!(text.contains(B) && text.contains(C), "{text}");
    }

    #[test]
    fn a_blocked_proof_takes_no_claim_until_it_is_repaired() {
        let seat = Seat::new("blocked");
        let path = proof_path(&seat.0, SLOT);
        let before = seat.meta();
        fs::remove_file(&path).expect("the proof goes");
        fs::create_dir(&path).expect("a directory in its place");
        assert!(claim_exposed(&seat.0, (SLOT, LAUNCH), B, ("w1", None)).is_err());
        assert_eq!(seat.meta(), before, "no claim without its exposure");
        assert_eq!(seat.reads(S1, A), Verdict::ProofDamaged);
        fs::remove_dir(&path).expect("the repair");
        assert!(seat.claim(B, "w2"));
    }

    #[test]
    fn a_turn_of_an_earlier_start_leaves_the_later_one_alone_unless_it_may_have_pasted() {
        let later = Proof::fresh(binding(S2), handed(A));
        let seat = Seat::new("later-refused");
        assert!(seat.claim(B, "w1"));
        seat.starts(&later);
        seat.release(B, "w1");
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(later.clone()));
        assert_eq!(seat.reads(S2, A), Verdict::Current);

        let pasted = Seat::new("later-pasted");
        assert!(pasted.claim(B, "w1"));
        pasted.starts(&later);
        pasted.pasted(S1, B, false);
        assert_eq!(pasted.reads(S2, A), Verdict::Stale);
    }

    #[test]
    fn a_late_refusal_leaves_the_claim_of_a_later_start_alone() {
        let seat = Seat::new("later-claim");
        assert!(seat.claim(B, "w1"));
        // S2 resumes under the same launch: its start clears the open claims.
        crate::meta::set_instructions(&seat.0, SLOT, LAUNCH, Some(A)).expect("S2's stamp");
        let OnDisk::Proof(before) = read_proof(&seat.0, SLOT) else {
            panic!("a proof")
        };
        seat.starts(&before.resumed(binding(S2), handed(A)).0);
        assert!(seat.claim(B, "w2"));
        let claimed = seat.meta();
        seat.release(B, "w1");
        assert_eq!(seat.meta(), claimed, "S2's claim");
        assert_eq!(seat.reads(S2, A), Verdict::Stale, "and its exposure");
        assert!(!seat.claim(B, "w3"), "still taken");
        release_exposed(&seat.0, (SLOT, LAUNCH), B, ("w2", Some(S2)))
            .expect("its own refusal")
            .expect("its exposure");
        assert_ne!(seat.meta(), claimed);
        assert!(seat.claim(B, "w3"), "free again");
        assert_eq!(seat.reads(S2, A), Verdict::Stale, "two attempts named it");
    }

    #[test]
    fn a_resume_that_hands_a_claimed_render_keeps_it_through_the_refusal() {
        let seat = Seat::new("resume-hands");
        assert!(seat.claim(B, "w1"));
        let OnDisk::Proof(before) = read_proof(&seat.0, SLOT) else {
            panic!("a proof")
        };
        let (resumed, added) = before.clone().resumed(binding(S2), handed(B));
        assert!(!added, "the attempt had named it");
        seat.starts(&resumed);
        seat.release(B, "w1");
        assert_eq!(seat.reads(S2, A), Verdict::Stale, "S2 was handed B");

        // The control: a resume that hands A leaves B to its attempt.
        let control = Seat::new("resume-hands-origin");
        assert!(control.claim(B, "w1"));
        control.starts(&before.clone().resumed(binding(S2), handed(A)).0);
        assert_eq!(control.reads(S2, A), Verdict::Stale);
        control.release(B, "w1");
        assert_eq!(control.reads(S2, A), Verdict::Current);

        // A failed exec takes back what it added, never the taken entry.
        let mut failed = resumed;
        failed.unresume(&before, added);
        let failing = Seat::new("resume-hands-failed");
        assert!(failing.claim(B, "w1"));
        failing.starts(&failed);
        failing.release(B, "w1");
        assert_eq!(failing.reads(S1, A), Verdict::Stale);
    }

    #[test]
    fn only_a_landed_turn_counts_as_sent_and_a_start_clears_it() {
        use crate::meta::{instructions_held, instructions_sent, set_instructions};
        let seat = Seat::new("sent");
        let rows = || {
            let meta = seat.meta();
            let own = |row: Option<&str>| row.map(str::to_owned);
            (
                own(instructions_held(&meta, SLOT, LAUNCH)),
                own(instructions_sent(&meta, SLOT, LAUNCH)),
            )
        };
        assert_eq!(rows(), (Some(A.to_owned()), None), "an argv stamp");
        for render in [B, A] {
            seat.pasted(S1, render, true);
            let landed = Some(render.to_owned());
            assert_eq!(rows(), (landed.clone(), landed), "also the argv's own text");
        }
        seat.pasted(S1, B, false);
        assert_eq!(rows().1.as_deref(), Some(A), "an unconfirmed turn");
        settle_pasted(&seat.0, (SLOT, "older"), B, Some(S1), true)
            .expect("another launch")
            .expect("its exposure");
        assert_eq!(rows().1.as_deref(), Some(A));
        set_instructions(&seat.0, SLOT, LAUNCH, Some(A)).expect("a new start");
        assert_eq!(rows(), (Some(A.to_owned()), None));
    }

    #[test]
    fn a_turn_claims_and_settles_only_for_the_start_it_looked_at() {
        let seat = Seat::new("start-moved");
        assert!(seat.claim(C, "w1"));
        let later = Proof::fresh(binding(S2), handed(A));
        seat.starts(&later);
        let before = seat.meta();
        // W1 looked at S1, and S2 published before W1 claimed.
        let late = claim_exposed(&seat.0, (SLOT, LAUNCH), B, ("w1", Some(S1)));
        assert!(!late.expect("the claim is decided"));
        assert_eq!(seat.meta(), before);
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(later.clone()));
        // W1's turn landed after S2 took the seat: S2 may have read it, but its
        // claims and stamps are not W1's.
        assert!(seat.claim(B, "w2"));
        let claimed = seat.meta();
        seat.pasted(S1, C, true);
        assert_eq!(seat.meta(), claimed);
        seat.release(B, "w1");
        assert_eq!(seat.meta(), claimed);
        assert_eq!(seat.reads(S2, A), Verdict::Stale);
        // The control: S2's own turn settles them.
        seat.pasted(S2, B, true);
        assert_ne!(seat.meta(), claimed);
        assert_eq!(
            crate::meta::instructions_sent(&seat.meta(), SLOT, LAUNCH),
            Some(B)
        );
    }

    #[test]
    fn a_possible_paste_that_cannot_be_recorded_leaves_no_proof_that_hides_it() {
        let failed = || Err(io::Error::other("the disk is full"));
        let later = Proof::fresh(binding(S2), handed(A));
        let OnDisk::Proof(resumed) = read_proof(&Seat::new("unrecorded-resume").0, SLOT) else {
            panic!("a proof")
        };
        let (resumed, added) = resumed.resumed(binding(S2), handed(B));
        assert!(added);
        let mut open = later.clone();
        open.attempt(B, "w2");
        // Nothing names it, or only a holder that can still take it back: W2
        // refused before its paste, or a resume whose exec returns.
        for proof in [later.clone(), open, resumed] {
            let seat = Seat::new("unrecorded");
            seat.starts(&proof);
            assert!(kept_or_gone(&seat.0, SLOT, B, Ok(())).is_ok());
            assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(proof));
            assert!(kept_or_gone(&seat.0, SLOT, B, failed()).is_err());
            refused(&seat.0, SLOT, B, "w2").expect("W2's refusal");
            assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Absent);
            assert_eq!(seat.reads(S2, A), Verdict::NotProved);
        }
        // The control: an entry nobody can take back already says it.
        let mut kept = later;
        kept.possibly_pasted(B);
        let seat = Seat::new("recorded");
        seat.starts(&kept);
        assert!(kept_or_gone(&seat.0, SLOT, B, failed()).is_err());
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(kept));
    }

    #[test]
    fn a_possible_paste_beside_an_unreadable_proof_leaves_none_to_read_later() {
        use std::os::unix::fs::PermissionsExt as _;
        let seat = Seat::new("unreadable");
        seat.starts(&Proof::fresh(binding(S2), handed(A)));
        let path = proof_path(&seat.0, SLOT);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("no read");
        if matches!(read_proof(&seat.0, SLOT), OnDisk::Proof(_)) {
            return; // A superuser reads it anyway.
        }
        assert!(matches!(read_proof(&seat.0, SLOT), OnDisk::Blocked(_)));
        let settled = settle_pasted(&seat.0, (SLOT, LAUNCH), B, Some(S1), false);
        assert!(settled.expect("the lock").is_err(), "it is told");
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Absent);

        // What cannot be removed stays, and the failure says so.
        fs::create_dir(&path).expect("a directory in its place");
        let settled = settle_pasted(&seat.0, (SLOT, LAUNCH), B, Some(S1), false);
        assert!(settled.expect("the lock").is_err());
        assert_eq!(seat.reads(S2, A), Verdict::ProofDamaged);
    }

    #[test]
    fn only_a_debt_of_this_seat_older_than_thirty_minutes_is_told() {
        let seat = Seat::new("told");
        let meta = crate::meta::Meta::parse(
            "session_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nprofile.main=p\nseat.worker.0=colead\nprofile.worker.0=p\n",
        );
        let own = "11111111-1111-4111-8111-111111111111";
        let owes = |slot: &str, session: &str, name: &str, since: i64| {
            let due = Due::seen(None, session, name, Class::Stale, since);
            fs::write(due_path(&seat.0, slot), due.render()).expect("a debt");
        };
        owes("main", own, "lead", 5_000);
        assert!(told_debts(&seat.0, &meta, 6_799).is_empty());
        let told = ("main".to_owned(), "lead".to_owned(), Class::Stale);
        assert_eq!(
            told_debts(&seat.0, &meta, 6_800),
            std::slice::from_ref(&told)
        );
        // An older debt of another session or of an earlier name of the seat.
        for (session, name) in [("another", "colead"), (own, "peer")] {
            owes("worker.0", session, name, 1);
            assert_eq!(
                told_debts(&seat.0, &meta, 6_800),
                std::slice::from_ref(&told)
            );
        }
    }

    #[test]
    fn a_captured_id_reaches_the_file_of_its_own_start_only() {
        let seat = Seat::new("captured");
        let waiting = Binding {
            conversation: PENDING.to_owned(),
            ..binding(S1)
        };
        let before = Proof::fresh(waiting, handed(A));
        seat.starts(&before);
        captured(&seat.0, SLOT, S2, "c1").expect("the id of another start is passed over");
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(before));
        captured(&seat.0, SLOT, S1, "c1").expect("the id is written");
        let bound = Proof::fresh(binding(S1), handed(A));
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Proof(bound));
        assert_eq!(seat.reads(S1, A), Verdict::Current);
    }

    #[test]
    fn an_unreadable_meta_takes_no_exposure_back_and_an_absent_one_is_no_failure() {
        let seat = Seat::new("meta-unreadable");
        assert!(seat.claim(B, "w1"));
        let meta = seat.0.join("meta");
        let mut bytes = seat.meta();
        bytes.extend_from_slice(b"note=\xff\n");
        fs::write(&meta, bytes).expect("a meta that is no text");
        let release = || release_exposed(&seat.0, (SLOT, LAUNCH), B, ("w1", Some(S1)));
        assert!(release().is_err(), "the claim may still stand");
        assert_eq!(seat.reads(S1, A), Verdict::Stale);

        fs::remove_file(&meta).expect("the meta goes");
        assert!(matches!(release(), Ok(Ok(()))));
    }

    #[test]
    fn a_missing_or_damaged_proof_gains_nothing_from_a_turn() {
        let seat = Seat::new("no-proof");
        let path = proof_path(&seat.0, SLOT);
        fs::remove_file(&path).expect("the proof goes");
        assert!(seat.claim(B, "w1"));
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Absent);
        fs::write(&path, "version=1\n").expect("a damaged proof");
        assert!(seat.claim(C, "w1"));
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Damaged);
        fs::write(&path, vec![b'x'; MAX_BYTES + 1]).expect("an oversize proof");
        assert_eq!(read_proof(&seat.0, SLOT), OnDisk::Damaged);
    }
}
