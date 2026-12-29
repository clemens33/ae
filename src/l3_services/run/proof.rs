//! What one start writes to the seat's proof file ([`crate::policy`]) before
//! its exec, and what it takes back when the exec returned.

use std::io::{self, Write};
use std::path::Path;

use crate::policy::files::{self, OnDisk};
use crate::policy::{Channel, Handed, PENDING, Proof};
use crate::tool::ToolKind;

/// The conversation this start opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Conversation {
    /// A new one, which has seen only what this start hands it.
    Fresh,
    /// The recorded one, which the probe found.
    Found,
    /// A slim Claude resume replaces the prompt because the snapshot is off.
    Replaced,
    /// One this start cannot name: the probe could not look, or the fresh id
    /// was not recorded.
    Unnamed,
}

/// What a start knows of the instructions it puts on its argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Start {
    pub(super) tool: ToolKind,
    pub(super) session: String,
    pub(super) agent: String,
    /// The session id and the store the argv was built from.
    pub(super) session_id: String,
    pub(super) store: String,
    /// The conversation the argv names, or [`PENDING`].
    pub(super) id: String,
    pub(super) conversation: Conversation,
    pub(super) handed: Handed,
}

impl Start {
    /// Whether launch `launch_id` can leave a proof at all.
    fn proves(&self, launch_id: &str) -> bool {
        Channel::of(self.tool) == Channel::Measured
            && !launch_id.is_empty()
            && self.conversation != Conversation::Unnamed
    }
}

/// What [`record`] wrote, for [`undo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Written {
    Nothing,
    /// A whole new file of this start.
    Created {
        start: String,
    },
    /// An exact resume that handed a new origin. Undo restores the whole proof.
    Replaced {
        start: String,
        before: Box<Proof>,
    },
    /// A resume that kept the origin and added at most one exposure.
    Resumed {
        start: String,
        before: Box<Proof>,
        added: bool,
    },
}

/// Record what `start` hands its conversation. No failure stops the start: the
/// proof of an earlier start that cannot be replaced is removed, so a later
/// resume finds no origin. One that has to stay is said and journaled, because a
/// later resume of the first text could then read as current.
///
/// # Errors
///
/// Only a failure to write `err`.
pub(super) fn record(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    start: &Start,
    err: &mut impl Write,
) -> io::Result<Written> {
    let before = files::read_proof(dir, slot);
    if !start.proves(launch_id) && before == OnDisk::Absent {
        return Ok(Written::Nothing);
    }
    record_after(dir, slot, launch_id, start, &before, err)
}

/// [`record`] for a start that found `before` when it began. The write and the
/// removal in its place share one hold of the meta lock. Without that hold, and
/// when another start wrote since, the file stays as it is.
fn record_after(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    start: &Start,
    before: &OnDisk,
    err: &mut impl Write,
) -> io::Result<Written> {
    let own = super::own_start(slot, launch_id);
    let held = crate::meta::lock(dir);
    let (why, stays) = match &held {
        Err(why) => (
            format!("the meta lock: {why}"),
            (files::read_proof(dir, slot) != OnDisk::Absent)
                .then(|| "that needs the lock too".to_owned()),
        ),
        Ok(_) if started(&files::read_proof(dir, slot)) != started(before) => (
            "another start wrote it since".to_owned(),
            Some("it is that start's".to_owned()),
        ),
        Ok(_) => {
            // A claim made since this start stamped its texts looked at the
            // start before it, and only this hold can tell.
            if let Err(why) = crate::meta::drop_claims_held(dir, slot, launch_id) {
                writeln!(
                    err,
                    "ae: could not clear the open instruction turns of {slot} ({}) — launching anyway",
                    why.cause()
                )?;
            }
            let why = match publish(dir, slot, launch_id, start, own) {
                Ok(Some(written)) => return Ok(written),
                Ok(None) => None,
                Err(why) => Some(why.to_string()),
            };
            match (why, files::remove_proof(dir, slot)) {
                (None, Ok(())) => return Ok(Written::Nothing),
                (why, removed) => (
                    why.unwrap_or_else(|| "this start proves nothing".to_owned()),
                    removed.err().map(|why| why.to_string()),
                ),
            }
        }
    };
    drop(held);
    let name = format!("{}{slot}", crate::policy::PROOF_PREFIX);
    if let Some(stays) = stays {
        let summary = format!(
            "could not record {name} ({why}) and did not remove it ({stays}); do not trust it for a later resume"
        );
        writeln!(err, "ae: {summary} — launching anyway")?;
        if let Err(why) = journal(dir, slot, start, &summary) {
            writeln!(err, "ae: could not journal that warning ({why})")?;
        }
    } else {
        writeln!(
            err,
            "ae: could not record {name} ({why}) — launching anyway; ae list shows this seat's instructions as not proved until a fresh conversation"
        )?;
    }
    err.flush()?;
    Ok(Written::Nothing)
}

/// The start a proof file names.
fn started(held: &OnDisk) -> Option<&str> {
    match held {
        OnDisk::Proof(proof) => Some(&proof.binding.start),
        _ => None,
    }
}

/// Write the proof of process `own` while the caller holds the meta lock.
/// `None` when this start proves nothing: an earlier proof has to go.
fn publish(
    dir: &Path,
    slot: &str,
    launch_id: &str,
    start: &Start,
    own: Option<String>,
) -> io::Result<Option<Written>> {
    if !start.proves(launch_id) {
        return Ok(None);
    }
    let own = own.ok_or_else(|| io::Error::other("ps could not name this process"))?;
    let process = own
        .strip_prefix(&format!("{slot}:{launch_id}:"))
        .unwrap_or_default();
    let meta = crate::meta::read_bytes(dir)?;
    let Some(mut now) = files::binding_of(&meta, slot, process)
        .filter(|now| now.launch_id == launch_id && now.tool == start.tool.as_str())
        .filter(|now| {
            now.session_id == start.session_id
                && now.seat == start.agent
                && now.store == start.store
        })
    else {
        // The meta does not record this start, so no reader could bind to it.
        return Ok(None);
    };
    let handed = start.handed.clone();
    if start.conversation == Conversation::Fresh {
        if start.tool.adapter().capture.is_needed() {
            // The id the meta holds, if any, is an earlier conversation's.
            PENDING.clone_into(&mut now.conversation);
        } else if now.conversation != start.id {
            // The row changed since the argv was built: what runs is another
            // conversation than the one a reader would bind to.
            return Ok(None);
        }
        files::write_proof(dir, slot, &Proof::fresh(now, handed))?;
        return Ok(Some(Written::Created { start: own }));
    }
    if now.conversation != start.id {
        return Ok(None);
    }
    match files::read_proof(dir, slot) {
        OnDisk::Blocked(why) => Err(io::Error::other(why)),
        // It proves nothing and is not this start's to replace.
        OnDisk::Damaged => Ok(Some(Written::Nothing)),
        OnDisk::Proof(before) if start.conversation == Conversation::Replaced => {
            files::write_proof(dir, slot, &Proof::fresh(now, handed))?;
            Ok(Some(Written::Replaced {
                start: own,
                before: Box::new(before),
            }))
        }
        OnDisk::Absent if start.conversation == Conversation::Replaced => {
            files::write_proof(dir, slot, &Proof::fresh(now, handed))?;
            Ok(Some(Written::Created { start: own }))
        }
        OnDisk::Proof(before) if before.continues(&now) => {
            let (after, added) = before.clone().resumed(now, handed);
            files::write_proof(dir, slot, &after)?;
            Ok(Some(Written::Resumed {
                start: own,
                before: Box::new(before),
                added,
            }))
        }
        OnDisk::Absent | OnDisk::Proof(_) => {
            files::write_proof(dir, slot, &Proof::unproved(now, handed))?;
            Ok(Some(Written::Created { start: own }))
        }
    }
}

/// Take back what this start wrote, for an exec that returned: only while the
/// file still names this very start, so a later one keeps its own.
///
/// # Errors
///
/// Only a failure to write `err`.
pub(super) fn undo(
    dir: &Path,
    slot: &str,
    written: Written,
    err: &mut impl Write,
) -> io::Result<()> {
    if let Err(why) = take_back(dir, slot, written) {
        writeln!(
            err,
            "ae: could not take back {}{slot} of the failed start ({why})",
            crate::policy::PROOF_PREFIX
        )?;
    }
    Ok(())
}

fn take_back(dir: &Path, slot: &str, written: Written) -> io::Result<()> {
    let start = match &written {
        Written::Nothing => return Ok(()),
        Written::Created { start }
        | Written::Replaced { start, .. }
        | Written::Resumed { start, .. } => start.clone(),
    };
    let _held = crate::meta::lock(dir)?;
    let OnDisk::Proof(mut proof) = files::read_proof(dir, slot) else {
        return Ok(());
    };
    if proof.binding.start != start {
        return Ok(());
    }
    match written {
        Written::Replaced { before, .. } => files::write_proof(dir, slot, &before),
        Written::Resumed { before, added, .. } => {
            proof.unresume(&before, added);
            files::write_proof(dir, slot, &proof)
        }
        Written::Nothing | Written::Created { .. } => files::remove_proof(dir, slot),
    }
}

fn journal(dir: &Path, slot: &str, start: &Start, summary: &str) -> io::Result<()> {
    let seat = (
        start.session.as_str(),
        start.session_id.as_str(),
        slot,
        start.agent.as_str(),
    );
    let action = crate::watchdog::INSTRUCTIONS_PROOF_ACTION;
    super::journal_seat(dir, seat, (action, ""), summary)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "each case owns a private session directory"
)]
mod tests {
    use super::*;
    use crate::policy::{Now, Verdict, verdict};
    use std::fs;
    use std::path::PathBuf;

    const ID: &str = "33333333-3333-4333-8333-333333333333";
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    const UUID: &str = "11111111-1111-4111-8111-111111111111";

    /// A session with the store and the conversation its argv is built from.
    struct Session(PathBuf, String, String);

    impl Session {
        fn new(tag: &str) -> Self {
            Self::storing(tag, "/home/x/.claude")
        }

        fn storing(tag: &str, store: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ae-run-proof-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a session directory");
            fs::write(
                dir.join("meta"),
                format!(
                    "session=S\nsession_id=11111111-1111-4111-8111-111111111111\nwork_dir=/w\nseat.main=lead\nprofile.main=x\nagent_bin.main=claude\nconfig_home.main={store}\nlaunch_id.main=tok\nharness_session.main={ID}\n"
                ),
            )
            .expect("a meta");
            Self(dir, store.to_owned(), ID.to_owned())
        }

        fn start(&self, conversation: Conversation, render: &str) -> Start {
            Start {
                tool: ToolKind::Claude,
                session: "S".to_owned(),
                agent: "lead".to_owned(),
                session_id: UUID.to_owned(),
                store: self.1.clone(),
                id: self.2.clone(),
                conversation,
                handed: Handed {
                    render: Some(render.to_owned()),
                    spend: Some(C.to_owned()),
                },
            }
        }

        fn starts(&self, conversation: Conversation, render: &str) -> (Written, String) {
            let mut err = Vec::new();
            let start = self.start(conversation, render);
            let written = record(&self.0, "main", "tok", &start, &mut err).expect("a sink");
            (written, String::from_utf8(err).expect("text"))
        }

        fn fails(&self, written: Written) {
            let mut err = Vec::new();
            undo(&self.0, "main", written, &mut err).expect("a sink");
            assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        }

        fn proof(&self) -> OnDisk {
            files::read_proof(&self.0, "main")
        }

        /// The proof of an earlier process that handed `render`.
        fn earlier(&self, render: &str) -> Proof {
            let meta = fs::read(self.0.join("meta")).expect("the meta");
            let bound = files::binding_of(&meta, "main", "1:MonDec2210").expect("a whole seat");
            let proof = Proof::fresh(
                bound,
                Handed {
                    render: Some(render.to_owned()),
                    spend: Some(C.to_owned()),
                },
            );
            files::write_proof(&self.0, "main", &proof).expect("the earlier proof");
            proof
        }

        /// What a reader says of this very process while its render is `render`.
        fn reads(&self, render: &str) -> Verdict {
            let meta = fs::read(self.0.join("meta")).expect("the meta");
            let own = super::super::own_start("main", "tok").expect("ps names this process");
            let process = own.strip_prefix("main:tok:").expect("this launch");
            let held = self.proof();
            let found = held.found();
            verdict(
                found,
                &Now {
                    binding: files::binding_of(&meta, "main", process),
                    live: Some(true),
                    channel: Channel::Measured,
                    render: Ok(render.to_owned()),
                    spend: None,
                    worker: false,
                },
            )
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_fresh_start_is_proved_and_a_failed_exec_takes_back_only_its_own_file() {
        let session = Session::new("fresh");
        let (written, said) = session.starts(Conversation::Fresh, A);
        assert_eq!(said, "");
        assert_eq!(session.reads(A), Verdict::Current);
        assert_eq!(session.reads(B), Verdict::Stale);
        session.fails(written.clone());
        assert_eq!(session.proof(), OnDisk::Absent);
        let later = session.earlier(B);
        session.fails(written);
        assert_eq!(
            session.proof(),
            OnDisk::Proof(later),
            "another start's file"
        );
    }

    #[test]
    fn slim_resume_replaces_the_origin_and_failed_exec_restores_the_prior_proof() {
        let session = Session::new("slim-resume");
        let before = session.earlier(A);
        let (written, _) = session.starts(Conversation::Replaced, B);
        assert_eq!(session.reads(B), Verdict::Current);
        session.fails(written);
        assert_eq!(session.proof(), OnDisk::Proof(before));
    }

    #[test]
    fn a_found_resume_keeps_the_origin_and_a_failed_one_gives_all_of_it_back() {
        let session = Session::new("resume");
        let mut before = session.earlier(A);
        let (_, said) = session.starts(Conversation::Found, A);
        assert_eq!((said.as_str(), session.reads(A)), ("", Verdict::Current));

        before.possibly_pasted(C);
        files::write_proof(&session.0, "main", &before).expect("an earlier exposure");
        let (written, _) = session.starts(Conversation::Found, B);
        for render in [A, B] {
            assert_eq!(session.reads(render), Verdict::Stale);
        }
        session.fails(written);
        assert_eq!(session.proof(), OnDisk::Proof(before));
    }

    #[test]
    fn a_resume_of_another_conversation_has_no_origin() {
        let mut session = Session::new("other");
        session.earlier(A);
        let meta = session.0.join("meta");
        let text = fs::read_to_string(&meta).expect("the meta");
        let other = text.replace(ID, "44444444-4444-4444-8444-444444444444");
        assert_ne!(other, text);
        fs::write(&meta, other).expect("another conversation");
        "44444444-4444-4444-8444-444444444444".clone_into(&mut session.2);
        session.starts(Conversation::Found, A);
        assert_eq!(session.reads(A), Verdict::NotProved);
    }

    #[test]
    fn a_missing_a_damaged_and_an_unprobed_proof_stay_three_cases() {
        let session = Session::new("three");
        let path = files::proof_path(&session.0, "main");
        let (written, _) = session.starts(Conversation::Found, B);
        assert_eq!(session.reads(B), Verdict::NotProved);
        let text = fs::read_to_string(&path).expect("the record of the resume");
        for row in [
            "origin=none\n".to_owned(),
            format!("exposed={B}:kept\n"),
            format!("handed={B}\n"),
            format!("handed_spend={C}\n"),
        ] {
            assert!(text.contains(&row), "{row} in {text}");
        }
        session.fails(written);
        assert_eq!(session.proof(), OnDisk::Absent);

        fs::write(&path, "version=1\n").expect("a damaged proof");
        let (written, said) = session.starts(Conversation::Found, B);
        assert_eq!((written, said.as_str()), (Written::Nothing, ""));
        assert_eq!(session.reads(B), Verdict::ProofDamaged);
        assert_eq!(fs::read(&path).expect("untouched"), b"version=1\n");

        session.earlier(A);
        let (written, _) = session.starts(Conversation::Unnamed, A);
        assert_eq!(written, Written::Nothing);
        assert_eq!(session.proof(), OnDisk::Absent);
    }

    #[test]
    fn a_proof_that_cannot_be_written_leaves_no_origin_for_a_later_resume() {
        // A store longer than the whole file may be has no place in the grammar.
        let session = Session::storing("unwritable", &format!("/{}", "x".repeat(9_000)));
        let path = files::proof_path(&session.0, "main");
        fs::write(&path, "the proof of an earlier start\n").expect("an old proof");
        let (written, said) = session.starts(Conversation::Fresh, B);
        assert_eq!(written, Written::Nothing);
        assert!(said.contains("could not record policy.main"), "{said}");
        assert_eq!(session.proof(), OnDisk::Absent);
        assert!(
            !session.0.join("events.jsonl").exists(),
            "nothing to warn of"
        );
    }

    #[test]
    fn a_meta_that_changed_since_the_argv_was_built_proves_nothing() {
        for (from, to) in [
            (ID, "44444444-4444-4444-8444-444444444444"),
            (UUID, "22222222-1111-4111-8111-111111111111"),
            ("/home/x/.claude", "/home/y/.claude"),
            ("seat.main=lead", "seat.main=boss"),
            ("agent_bin.main=claude", "agent_bin.main=codex"),
            ("launch_id.main=tok", "launch_id.main=kot"),
        ] {
            for conversation in [Conversation::Fresh, Conversation::Found] {
                let session = Session::new("snapshot");
                session.earlier(A);
                let meta = session.0.join("meta");
                let text = fs::read_to_string(&meta).expect("the meta");
                assert!(text.contains(from));
                fs::write(&meta, text.replace(from, to)).expect("a concurrent change");
                let (written, said) = session.starts(conversation, A);
                assert_eq!((written, said.as_str()), (Written::Nothing, ""), "{from}");
                assert_eq!(session.proof(), OnDisk::Absent, "{from}");
                // The same with no earlier proof to remove.
                let (written, said) = session.starts(conversation, A);
                assert_eq!((written, said.as_str()), (Written::Nothing, ""), "{from}");
                assert_eq!(session.proof(), OnDisk::Absent, "{from}");
            }
        }
    }

    #[test]
    fn a_tool_whose_instructions_are_not_measured_leaves_no_proof() {
        let session = Session::new("unmeasured");
        let meta = session.0.join("meta");
        let text = fs::read_to_string(&meta).expect("the meta");
        let other = text.replace("agent_bin.main=claude", "agent_bin.main=gemini");
        assert_ne!(other, text);
        fs::write(&meta, other).expect("another tool");
        for conversation in [Conversation::Fresh, Conversation::Found] {
            let start = Start {
                tool: ToolKind::Gemini,
                ..session.start(conversation, A)
            };
            let mut err = Vec::new();
            let written = record(&session.0, "main", "tok", &start, &mut err).expect("a sink");
            assert_eq!((written, err.is_empty()), (Written::Nothing, true));
            assert_eq!(session.proof(), OnDisk::Absent);
        }
    }

    #[test]
    fn a_start_touches_only_the_proof_it_found_and_only_under_the_lock() {
        let session = Session::new("since");
        let later = session.earlier(B);
        let journal = || fs::read_to_string(session.0.join("events.jsonl")).unwrap_or_default();
        let mut older = later.clone();
        "main:tok:7:MonDec2209".clone_into(&mut older.binding.start);
        let fresh = session.start(Conversation::Fresh, A);
        let after = |before: &OnDisk| {
            let mut err = Vec::new();
            let written = record_after(&session.0, "main", "tok", &fresh, before, &mut err);
            (
                written.expect("a sink"),
                String::from_utf8(err).expect("text"),
            )
        };
        // It could write, but another start did so since.
        for before in [OnDisk::Absent, OnDisk::Damaged, OnDisk::Proof(older)] {
            let (written, said) = after(&before);
            assert_eq!(written, Written::Nothing);
            assert!(said.contains("another start wrote it since"), "{said}");
            assert_eq!(session.proof(), OnDisk::Proof(later.clone()));
        }
        assert_eq!(journal().matches("policy.main").count(), 3);

        let lock = crate::store::open(&session.0).meta_lock();
        let _ = fs::remove_file(&lock);
        fs::create_dir_all(&lock).expect("a lock nobody can open");
        let (written, said) = after(&OnDisk::Proof(later.clone()));
        assert_eq!(written, Written::Nothing);
        assert!(said.contains("the meta lock"), "{said}");
        assert_eq!(session.proof(), OnDisk::Proof(later.clone()));
        assert_eq!(journal().matches("policy.main").count(), 4);

        fs::remove_dir(&lock).expect("the repair");
        let (written, said) = after(&OnDisk::Proof(later));
        assert!(matches!(written, Written::Created { .. }), "{said}");
        assert_eq!(session.reads(A), Verdict::Current);
    }

    #[test]
    fn a_claim_made_between_the_stamp_and_the_proof_of_a_start_goes_with_it() {
        use crate::meta::{claim_exposed, instructions_unsettled, release_exposed};
        let session = Session::new("between");
        let earlier = session.earlier(A).binding.start;
        let meta = || crate::meta::read_bytes(&session.0).expect("the meta");
        // S2 stamped its texts; the watchdog still finds the proof of S1.
        crate::meta::set_instructions(&session.0, "main", "tok", Some(A)).expect("S2's stamp");
        let owner = ("w1", Some(earlier.as_str()));
        assert!(claim_exposed(&session.0, ("main", "tok"), B, owner).expect("the claim"));
        assert!(instructions_unsettled(&meta(), "main", "tok", B));
        session.starts(Conversation::Fresh, A);
        assert!(!instructions_unsettled(&meta(), "main", "tok", B));
        release_exposed(&session.0, ("main", "tok"), B, owner)
            .expect("W1's refusal")
            .expect("its exposure");
        assert_eq!(session.reads(A), Verdict::Current);
        let start = files::proved_start(&session.0, "main");
        let owner = ("w2", start.as_deref());
        let again = claim_exposed(&session.0, ("main", "tok"), B, owner);
        assert!(again.expect("the claim"), "the turn is not lost");
    }

    #[test]
    fn a_proof_that_cannot_even_be_removed_is_said_and_journaled() {
        let session = Session::new("stuck");
        let path = files::proof_path(&session.0, "main");
        fs::create_dir_all(path.join("child")).expect("a directory in its place");
        for conversation in [
            Conversation::Fresh,
            Conversation::Found,
            Conversation::Unnamed,
        ] {
            let (written, said) = session.starts(conversation, A);
            assert_eq!(written, Written::Nothing);
            assert!(said.contains("did not remove it"), "{said}");
        }
        let journal = fs::read_to_string(session.0.join("events.jsonl")).expect("a journal");
        assert_eq!(journal.matches("policy.main").count(), 3, "{journal}");
        assert!(path.join("child").is_dir());
        assert_eq!(session.reads(A), Verdict::ProofDamaged);
    }
}
