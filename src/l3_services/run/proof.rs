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
    pub(super) conversation: Conversation,
    pub(super) handed: Handed,
}

/// What [`record`] wrote, for [`undo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Written {
    Nothing,
    /// A whole new file of this start.
    Created {
        start: String,
    },
    /// The file of an earlier start, now of this one.
    Resumed {
        start: String,
        before: Box<Proof>,
        added: bool,
    },
}

/// Record what `start` hands its conversation. No failure stops the start: a
/// proof that cannot be written is removed, so a later resume finds no origin,
/// and one that cannot be removed either is said and journaled, because a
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
    let why = match publish(dir, slot, launch_id, start) {
        Ok(written) => return Ok(written),
        Err(why) => why,
    };
    let name = format!("{}{slot}", crate::policy::PROOF_PREFIX);
    match remove(dir, slot) {
        Ok(()) => writeln!(
            err,
            "ae: could not record {name} ({why}) — launching anyway; ae list shows this seat's instructions as not proved until a fresh conversation"
        )?,
        Err(stuck) => {
            let summary = format!(
                "could not record {name} ({why}) and could not remove it ({stuck}); do not trust it for a later resume"
            );
            writeln!(err, "ae: {summary} — launching anyway")?;
            if let Err(why) = journal(dir, slot, start, &summary) {
                writeln!(err, "ae: could not journal that warning ({why})")?;
            }
        }
    }
    err.flush()?;
    Ok(Written::Nothing)
}

fn publish(dir: &Path, slot: &str, launch_id: &str, start: &Start) -> io::Result<Written> {
    let measured = Channel::of(start.tool) == Channel::Measured;
    if !measured || launch_id.is_empty() || start.conversation == Conversation::Unnamed {
        return remove(dir, slot).map(|()| Written::Nothing);
    }
    let own = super::own_start(slot, launch_id)
        .ok_or_else(|| io::Error::other("ps could not name this process"))?;
    let process = own
        .strip_prefix(&format!("{slot}:{launch_id}:"))
        .unwrap_or_default();
    let _held = crate::meta::lock(dir)?;
    let meta = crate::meta::read_bytes(dir)?;
    let Some(mut now) = files::binding_of(&meta, slot, process)
        .filter(|now| now.launch_id == launch_id && now.tool == start.tool.as_str())
    else {
        // The meta does not record this start, so no reader could bind to it.
        return remove(dir, slot).map(|()| Written::Nothing);
    };
    let handed = start.handed.clone();
    if start.conversation == Conversation::Fresh {
        if start.tool.adapter().capture.is_needed() {
            // The id the meta holds, if any, is an earlier conversation's.
            PENDING.clone_into(&mut now.conversation);
        }
        files::write_proof(dir, slot, &Proof::fresh(now, handed))?;
        return Ok(Written::Created { start: own });
    }
    match files::read_proof(dir, slot) {
        OnDisk::Blocked(why) => Err(io::Error::other(why)),
        // It proves nothing and is not this start's to replace.
        OnDisk::Damaged => Ok(Written::Nothing),
        OnDisk::Proof(before) if before.continues(&now) => {
            let (after, added) = before.clone().resumed(now, handed);
            files::write_proof(dir, slot, &after)?;
            Ok(Written::Resumed {
                start: own,
                before: Box::new(before),
                added,
            })
        }
        OnDisk::Absent | OnDisk::Proof(_) => {
            files::write_proof(dir, slot, &Proof::unproved(now, handed))?;
            Ok(Written::Created { start: own })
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
        Written::Created { start } | Written::Resumed { start, .. } => start.clone(),
    };
    let _held = crate::meta::lock(dir)?;
    let OnDisk::Proof(mut proof) = files::read_proof(dir, slot) else {
        return Ok(());
    };
    if proof.binding.start != start {
        return Ok(());
    }
    match written {
        Written::Resumed { before, added, .. } => {
            proof.unresume(&before, added);
            files::write_proof(dir, slot, &proof)
        }
        Written::Nothing | Written::Created { .. } => remove(dir, slot),
    }
}

fn remove(dir: &Path, slot: &str) -> io::Result<()> {
    match std::fs::remove_file(files::proof_path(dir, slot)) {
        Err(why) if why.kind() != io::ErrorKind::NotFound => Err(why),
        _ => Ok(()),
    }
}

fn journal(dir: &Path, slot: &str, start: &Start, summary: &str) -> io::Result<()> {
    let session_id = super::meta_session_id(dir);
    let line = crate::effort::line(
        crate::time::Timestamp::now(),
        &crate::effort::DiscardSeat {
            session: &start.session,
            session_id: &session_id,
            slot,
            agent: &start.agent,
        },
        crate::watchdog::INSTRUCTIONS_PROOF_ACTION,
        "",
        summary,
    );
    crate::store::open(dir)
        .append_event(&format!("{line}\n"))
        .map_err(|why| io::Error::other(why.to_string()))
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

    struct Session(PathBuf);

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
            Self(dir)
        }

        fn starts(&self, conversation: Conversation, render: &str) -> (Written, String) {
            let mut err = Vec::new();
            let start = Start {
                tool: ToolKind::Claude,
                session: "S".to_owned(),
                agent: "lead".to_owned(),
                conversation,
                handed: Handed {
                    render: Some(render.to_owned()),
                    spend: Some(C.to_owned()),
                },
            };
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
        let session = Session::new("other");
        session.earlier(A);
        let meta = session.0.join("meta");
        let text = fs::read_to_string(&meta).expect("the meta");
        let other = text.replace(ID, "44444444-4444-4444-8444-444444444444");
        assert_ne!(other, text);
        fs::write(&meta, other).expect("another conversation");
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
            assert!(said.contains("could not remove it"), "{said}");
        }
        let journal = fs::read_to_string(session.0.join("events.jsonl")).expect("a journal");
        assert_eq!(journal.matches("policy.main").count(), 3, "{journal}");
        assert!(path.join("child").is_dir());
        assert_eq!(session.reads(A), Verdict::ProofDamaged);
    }
}
