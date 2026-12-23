//! The steps of one refresh, in their order, and what each one leaves behind.

use super::seat::{self, Seat};
use super::{Ask, EXIT_FAILED};
use crate::error::Result;
use crate::policy::files::{self, OnDisk};
use crate::policy::{NotRefreshed, Proof};
use crate::refresh_facts::{
    self as facts, Baseline, Facts, Failed, Fault, Phase, Refusal, Refused, Run,
};
use crate::reseat::Restarted;
use crate::seatcompact::Observation;
use crate::seatcompact_run::OneSeat;
use crate::time::Timestamp;
use crate::{meta, store};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

/// The gap between two readings of the seat.
const LOOK_GAP: Duration = Duration::from_millis(500);
/// How long the resumed start may take to show what it chose.
const RESUME_WAIT: Duration = Duration::from_secs(15);
/// How long the resumed seat may take to draw an input box.
const READY_WAIT: Duration = Duration::from_mins(1);
/// How long the vendor's record may trail the seat's idle frame.
const RECORD_WAIT: Duration = Duration::from_secs(15);

/// How a run ended, short of a proved refresh.
enum End {
    /// Nothing was stopped.
    Refused(Refused),
    /// The seat's start was ended, or was about to be.
    Failed(Failed, After),
}

/// Where a failure leaves the seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The start that ran before still runs.
    Untouched,
    /// The tool was ended and does not run.
    Shell,
    /// The resumed start runs.
    Resumed,
}

impl After {
    fn told(self, seat: &Seat) -> String {
        let (session, agent) = (&seat.session, &seat.target.agent);
        match self {
            Self::Untouched => format!("Nothing was stopped: '{agent}' runs as before."),
            Self::Shell => format!(
                "'{agent}' was stopped and does not run. Its conversation is kept; {}/relaunch {agent} starts it again.",
                seat.dir.display()
            ),
            Self::Resumed => format!(
                "'{agent}' runs its conversation again, but ae does not count its instructions as current. Read ae brief {session} before you decide on another refresh."
            ),
        }
    }
}

impl From<Refused> for End {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

/// Refresh the seat `ask` names for `actor`, who must bind it by uuid when
/// `bound`.
pub(super) fn refresh(
    root: &Path,
    ask: &Ask,
    (actor, bound): (&str, bool),
    began: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8> {
    let seat = match seat::place(root, ask, bound) {
        Ok(seat) => seat,
        Err(refused) => return super::refuse(&refused, err),
    };
    match steps(root, &seat, actor, began, err)? {
        Ok(note) => {
            writeln!(
                out,
                "refreshed {}:{} — resumed with the current instructions and compacted{note}",
                seat.session, seat.target.agent
            )?;
            Ok(0)
        }
        Err(End::Refused(refused)) => super::refuse(&refused, err),
        Err(End::Failed(failed, after)) => {
            writeln!(
                err,
                "ae refresh: failed ({}). {}",
                failed.reason(),
                after.told(&seat)
            )?;
            Ok(EXIT_FAILED)
        }
    }
}

/// Every step after the seat was placed. The value of a proved refresh is what
/// its report adds.
fn steps(
    root: &Path,
    seat: &Seat,
    actor: &str,
    began: Timestamp,
    err: &mut impl Write,
) -> Result<std::result::Result<String, End>> {
    let old = match seat.endable() {
        Ok(old) => old,
        Err(refused) => return Ok(Err(refused.into())),
    };
    let _held = match seat.hold() {
        Ok(held) => held,
        Err(refused) => return Ok(Err(refused.into())),
    };
    let events = store::open(&seat.dir).complete_records();
    if let Some((id, phase)) = facts::unfinished(&events, &seat.target.slot) {
        writeln!(
            err,
            "ae refresh: note: run {id} of this seat ended after '{phase}' without a result; it is not continued."
        )?;
    }
    let run = seat.run(actor);
    let (new, baseline) = match restarted(root, seat, &run, &old, began) {
        Ok(resumed) => resumed,
        Err(end) => return Ok(Err(end)),
    };
    let handed = baseline.handed().render.clone();
    let row = |reason| Facts {
        start: Some(&new),
        handed: handed.as_deref(),
        reason,
    };
    let ended = compacted(root, seat, &run, (&new, &baseline), row(None));
    let note = match ended.and_then(|()| publish(root, seat, &new, &baseline)) {
        Ok(note) => note,
        Err(failed) => {
            let reason = failed.reason();
            if let Err(why) = seat.log(&run, Phase::Failed, row(Some(&reason))) {
                writeln!(err, "ae refresh: the journal is incomplete: {why}")?;
            }
            return Ok(Err(End::Failed(failed, After::Resumed)));
        }
    };
    if let Err(why) = seat.log(&run, Phase::Done, row(None)) {
        writeln!(
            err,
            "ae refresh: refreshed, but the journal is incomplete: {why}"
        )?;
        return Ok(Err(End::Failed(
            Failed::new(Fault::Journal, "the row 'done' was not written"),
            After::Resumed,
        )));
    }
    Ok(Ok(note))
}

/// Admit the seat, end its start `old` and start its conversation again, all
/// under the lifecycle lock. Returns the new start and the proof it left.
fn restarted(
    root: &Path,
    seat: &Seat,
    run: &Run,
    old: &str,
    began: Timestamp,
) -> std::result::Result<(String, Proof), End> {
    let _lifecycle = crate::lifecycle::lock(root, &seat.session).map_err(|why| {
        Refused::new(
            Refusal::Busy,
            format!("another lifecycle operation holds the session ({why})"),
        )
    })?;
    seat.watchdog_keeps_away()
        .map_err(|why| Refused::new(Refusal::Watchdog, why))?;
    seat.owes()?;
    seat.resumable()?;
    seat.undeclared()?;
    seat.quiet()?;
    let mut word = LastWord {
        seat,
        run,
        old,
        began,
        strict: None,
        end: None,
    };
    let mut said = Vec::new();
    let restarted = crate::reseat::restart_locked(
        &seat.dir,
        &seat.session,
        &seat.target,
        &mut || word.speak(),
        &mut said,
    );
    let LastWord { strict, end, .. } = word;
    if let Some(end) = end {
        return Err(end);
    }
    let said = String::from_utf8_lossy(&said).into_owned();
    let fault = |phase, failed: Failed, after| {
        let reason = failed.reason();
        let facts = Facts {
            start: (after == After::Untouched).then_some(old),
            handed: None,
            reason: Some(&reason),
        };
        // The outcome is told either way; a row that fails leaves the run open.
        let _ = seat.log(run, phase, facts);
        Err(End::Failed(failed, after))
    };
    match restarted {
        Ok(Restarted::Started) => {}
        Ok(Restarted::Kept(class)) => return Err(kept(class, &said).into()),
        Ok(Restarted::NotRespawned) => {
            let mut detail = "tmux would not end the tool".to_owned();
            if let Some(Err(why)) = strict.map(|strict| strict.restore(&seat.dir)) {
                detail.push_str("; ");
                detail.push_str(&why);
            }
            let failed = Failed::new(Fault::RespawnRefused, detail);
            return fault(Phase::Refused, failed, After::Untouched);
        }
        Ok(Restarted::NotStarted) => {
            let failed = Failed::new(Fault::StartRefused, said);
            return fault(Phase::ResumeFailed, failed, After::Shell);
        }
        Err(why) => {
            let failed = Failed::new(Fault::StartRefused, why.to_string());
            return fault(Phase::ResumeFailed, failed, After::Shell);
        }
    }
    let (new, proof) = match resumed(seat, old) {
        Ok(resumed) => resumed,
        Err((new, failed)) => {
            let reason = failed.reason();
            let facts = Facts {
                start: new.as_deref(),
                handed: None,
                reason: Some(&reason),
            };
            let _ = seat.log(run, Phase::Failed, facts);
            return Err(End::Failed(failed, After::Resumed));
        }
    };
    let facts = Facts {
        start: Some(&new),
        handed: proof.handed().render.as_deref(),
        reason: None,
    };
    seat.log(run, Phase::Resumed, facts)
        .map_err(|why| End::Failed(Failed::new(Fault::Journal, why), After::Resumed))?;
    Ok((new, proof))
}

/// Why the stop kept the tool, in the words of a refusal.
fn kept(class: crate::autoreseat::CauseClass, said: &str) -> Refused {
    use crate::autoreseat::CauseClass;
    match class {
        CauseClass::Busy => Refused::new(Refusal::Busy, "a turn started while ae looked"),
        CauseClass::Lock => Refused::new(Refusal::Busy, "a message is being delivered to it"),
        CauseClass::BackgroundTask => {
            Refused::new(Refusal::Background, "a background task of the seat runs")
        }
        CauseClass::UnknownFrame => Refused::new(
            Refusal::UnknownFrame,
            "ae cannot prove from the frame that the seat is idle",
        ),
        _ => Refused::new(Refusal::Seat, said),
    }
}

/// The last reading before the stop, under the lifecycle lock and the pane's
/// send-lock, and the two durable records the stop needs.
struct LastWord<'a> {
    seat: &'a Seat,
    run: &'a Run,
    old: &'a str,
    began: Timestamp,
    strict: Option<Strict>,
    end: Option<End>,
}

impl LastWord<'_> {
    /// Whether the start may be ended now.
    fn speak(&mut self) -> bool {
        match self.judge() {
            Ok(strict) => {
                self.strict = Some(strict);
                true
            }
            Err(end) => {
                self.end = Some(end);
                false
            }
        }
    }

    fn judge(&self) -> std::result::Result<Strict, End> {
        let seat = self.seat;
        seat.quiet()?;
        std::thread::sleep(LOOK_GAP);
        seat.still(self.old)
            .map_err(|why| Refused::new(Refusal::Seat, why))?;
        seat.undeclared()?;
        seat.quiet()?;
        seat.untouched(self.began)?;
        let facts = Facts {
            start: Some(self.old),
            ..Facts::default()
        };
        seat.log(self.run, Phase::Stopping, facts).map_err(|why| {
            Refused::new(
                Refusal::Journal,
                format!("the row 'stopping' was not written: {why}"),
            )
        })?;
        let line = format!("{} {}", seat.conversation, seat.launch);
        Strict::stage(&seat.dir, &seat.target.slot, &line).map_err(|why| {
            let failed = Failed::new(Fault::StrictRecord, why);
            let reason = failed.reason();
            let facts = Facts {
                reason: Some(&reason),
                ..facts
            };
            let _ = seat.log(self.run, Phase::Refused, facts);
            End::Failed(failed, After::Untouched)
        })
    }
}

/// The strict resume record ([`crate::run::must_resume_marker`]) with the line
/// of this seat added, and what stood there before.
struct Strict {
    path: std::path::PathBuf,
    before: Option<Vec<u8>>,
}

impl Strict {
    fn stage(dir: &Path, slot: &str, line: &str) -> std::result::Result<Self, String> {
        let path = crate::run::must_resume_marker(dir, slot);
        let before = match store::read_nofollow_capped(&path, crate::run::MUST_RESUME_CAP) {
            Ok(store::SourceRead::Absent) => None,
            Ok(store::SourceRead::Ready(bytes)) => Some(bytes),
            Ok(store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why)) => {
                return Err(format!("{} cannot be used ({why})", path.display()));
            }
            Err(store::Oversized) => return Err(format!("{} is too long", path.display())),
        };
        let next = facts::with_line(before.as_deref().unwrap_or_default(), line);
        if u64::try_from(next.len()).unwrap_or(u64::MAX) > crate::run::MUST_RESUME_CAP {
            return Err(format!("{} has no room for one line more", path.display()));
        }
        let strict = Self { path, before };
        match strict.put(dir, Some(&next)) {
            Ok(()) => Ok(strict),
            Err(why) => Err(match strict.restore(dir) {
                Ok(()) => why.to_string(),
                Err(also) => format!("{why}; {also}"),
            }),
        }
    }

    fn put(&self, dir: &Path, bytes: Option<&[u8]>) -> std::io::Result<()> {
        match bytes {
            Some(bytes) => store::publish_private(&self.path, bytes)?,
            None => match std::fs::remove_file(&self.path) {
                Err(why) if why.kind() != std::io::ErrorKind::NotFound => return Err(why),
                _ => {}
            },
        }
        crate::reseat::sync_dir(dir)
    }

    fn restore(&self, dir: &Path) -> std::result::Result<(), String> {
        self.put(dir, self.before.as_deref())
            .map_err(|why| format!("{} was not put back: {why}", self.path.display()))
    }
}

/// Wait for the start that follows `old` and the proof it left.
fn resumed(
    seat: &Seat,
    old: &str,
) -> std::result::Result<(String, Proof), (Option<String>, Failed)> {
    let deadline = Instant::now() + RESUME_WAIT;
    loop {
        let new = seat.start().filter(|new| new != old);
        let failed = match new.as_deref().map(|new| seat.resumed_proof(new)) {
            Some(Ok(proof)) => return Ok((new.unwrap_or_default(), proof)),
            Some(Err(failed)) => failed,
            None => Failed::new(Fault::NotResumed, "ae cannot name the new start"),
        };
        if failed.why == Fault::Exposed || Instant::now() >= deadline {
            return Err((new, failed));
        }
        std::thread::sleep(LOOK_GAP);
    }
}

/// Checkpoint and compact start `new`, and prove both from the vendor's own
/// record. `row` is what every row about that start says.
fn compacted(
    root: &Path,
    seat: &Seat,
    run: &Run,
    (new, _): (&str, &Proof),
    row: Facts<'_>,
) -> std::result::Result<(), Failed> {
    ready(seat)?;
    seat.still(new)
        .map_err(|why| Failed::new(Fault::Drift, why))?;
    let mut before: Option<Baseline> = None;
    let mut gap: Option<Failed> = None;
    let mut last_word = || match dispatchable(seat, new) {
        Ok(baseline) => match seat.log(run, Phase::Compacting, row) {
            Ok(()) => {
                before = Some(baseline);
                true
            }
            Err(why) => {
                gap = Some(Failed::new(Fault::Journal, why));
                false
            }
        },
        Err(failed) => {
            gap = Some(failed);
            false
        }
    };
    let slot = &seat.target.slot;
    let ended = crate::seatcompact_run::run_one(
        root,
        &seat.session,
        slot,
        &run.id,
        &mut last_word,
        &mut std::io::sink(),
    )
    .map_err(|why| Failed::new(Fault::Journal, why.to_string()))?;
    if let Some(failed) = gap {
        return Err(failed);
    }
    match ended {
        OneSeat::NoCheckpoint => Err(Failed::new(
            Fault::CheckpointTimeout,
            "the seat did not save its state and answer in time; nothing was compacted",
        )),
        OneSeat::NotDispatched(why) => Err(Failed::new(Fault::NotDispatched, why)),
        OneSeat::Watched(Observation::Idle) => recorded(seat, before.as_ref()),
        OneSeat::Watched(seen) => Err(Failed::new(Fault::NoCompactionRecord, seen.word())),
    }
}

/// Wait for a box that a checkpoint request can go into.
fn ready(seat: &Seat) -> std::result::Result<(), Failed> {
    let deadline = Instant::now() + READY_WAIT;
    loop {
        let refused = match seat.look().as_ref().map(facts::input_ready) {
            Some(Ok(())) => return Ok(()),
            Some(Err(refused)) => refused.detail,
            None => "ae could not read the pane".to_owned(),
        };
        if Instant::now() >= deadline {
            return Err(Failed::new(Fault::NotReady, refused));
        }
        std::thread::sleep(LOOK_GAP);
    }
}

/// Whether the compaction may go in now, and the conversation file as it is
/// before it.
fn dispatchable(seat: &Seat, new: &str) -> std::result::Result<Baseline, Failed> {
    seat.still(new)
        .map_err(|why| Failed::new(Fault::Drift, why))?;
    seat.quiet()
        .map_err(|refused| Failed::new(Fault::NotIdle, refused.detail))?;
    seat.store_file()
        .and_then(|path| Baseline::read(seat.tool, &seat.conversation, &path))
        .map_err(|why| Failed::new(Fault::Store, why))
}

/// Wait for the vendor's record of the compaction, past `before`.
fn recorded(seat: &Seat, before: Option<&Baseline>) -> std::result::Result<(), Failed> {
    let none = |why: String| Failed::new(Fault::NoCompactionRecord, why);
    let before = before.ok_or_else(|| none("ae has no reading from before it".to_owned()))?;
    let deadline = Instant::now() + RECORD_WAIT;
    loop {
        let found = seat
            .store_file()
            .and_then(|path| before.compacted(seat.tool, &seat.conversation, &path))
            .map_err(none)?;
        if found {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(none(
                "the conversation file has no new compaction record".to_owned(),
            ));
        }
        std::thread::sleep(LOOK_GAP);
    }
}

/// Make the seat of start `new` current, when it still is what `baseline`
/// describes. Returns what the report adds.
fn publish(
    root: &Path,
    seat: &Seat,
    new: &str,
    baseline: &Proof,
) -> std::result::Result<String, Failed> {
    let drift = |why: String| Failed::new(Fault::Drift, why);
    let _lifecycle = crate::lifecycle::lock(root, &seat.session)
        .map_err(|why| Failed::new(Fault::ProofWrite, why.to_string()))?;
    seat.watchdog_keeps_away().map_err(drift)?;
    seat.still(new).map_err(drift)?;
    let _meta =
        meta::lock(&seat.dir).map_err(|why| Failed::new(Fault::ProofWrite, why.to_string()))?;
    let slot = seat.target.slot.as_str();
    let texts = crate::run::current_texts(&seat.dir, slot)
        .map_err(|why| Failed::new(Fault::ConfigChanged, why))?;
    let OnDisk::Proof(proof) = files::read_proof(&seat.dir, slot) else {
        return Err(drift("the proof of its instructions is gone".to_owned()));
    };
    let render = crate::run::instructions_fingerprint(&texts.context);
    let next = proof
        .refreshed(baseline, &render)
        .map_err(|why| match why {
            NotRefreshed::Drift => drift("the proof of its instructions changed".to_owned()),
            NotRefreshed::Exposed => Failed::new(
                Fault::Exposed,
                "another instructions text may have reached it since it resumed",
            ),
            NotRefreshed::ConfigChanged => Failed::new(
                Fault::ConfigChanged,
                "its instructions changed again after it resumed",
            ),
        })?;
    files::write_proof(&seat.dir, slot, &next)
        .map_err(|why| Failed::new(Fault::ProofWrite, why.to_string()))?;
    let spend = texts.spend_digest();
    Ok(if !texts.worker || spend.is_none() {
        String::new()
    } else if spend == next.handed().spend {
        "; its spend policy pointer is not verified".to_owned()
    } else {
        "; render refreshed, spend policy changed since, pointer not verified".to_owned()
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture owns its scratch session directory"
)]
mod tests {
    use super::*;
    use crate::autoreseat::CauseClass;

    #[test]
    fn a_kept_tool_is_refused_in_the_words_of_its_cause() {
        for (class, why) in [
            (CauseClass::Busy, Refusal::Busy),
            (CauseClass::Lock, Refusal::Busy),
            (CauseClass::BackgroundTask, Refusal::Background),
            (CauseClass::UnknownFrame, Refusal::UnknownFrame),
            (CauseClass::Other, Refusal::Seat),
        ] {
            let refused = kept(class, "Error: ae reseat s lead");
            assert_eq!(refused.why, why);
            assert!(why == Refusal::Seat || !refused.detail.contains("reseat"));
        }
    }

    #[test]
    fn the_strict_record_gains_one_line_and_goes_back_byte_for_byte() {
        let dir = std::env::temp_dir().join(format!("ae-refresh-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a session directory");
        let path = crate::run::must_resume_marker(&dir, "main");
        let held = || std::fs::read(&path).ok();
        let stage = || Strict::stage(&dir, "main", "c1 tok");

        let staged = stage().expect("no record yet");
        assert_eq!(held().as_deref(), Some(&b"c1 tok\n"[..]));
        staged.restore(&dir).expect("it goes back");
        assert_eq!(held(), None);

        std::fs::write(&path, "c0 old").expect("a record without its line feed");
        let staged = stage().expect("it joins");
        assert_eq!(held().as_deref(), Some(&b"c0 old\nc1 tok\n"[..]));
        staged.restore(&dir).expect("it goes back");
        assert_eq!(held().as_deref(), Some(&b"c0 old"[..]));

        let cap = usize::try_from(crate::run::MUST_RESUME_CAP).expect("a small cap");
        for bytes in [vec![b'x'; cap], vec![b'x'; cap + 1]] {
            std::fs::write(&path, &bytes).expect("a full record");
            assert!(stage().is_err());
            assert_eq!(held(), Some(bytes), "a refusal leaves it alone");
        }

        std::fs::remove_file(&path).expect("the record");
        let other = dir.join("other");
        std::fs::write(&other, "mine").expect("a foreign file");
        std::os::unix::fs::symlink(&other, &path).expect("a link");
        assert!(stage().is_err(), "never through a link");
        assert_eq!(std::fs::read(&other).expect("the foreign file"), b"mine");
        std::fs::remove_file(&path).expect("the link");
        std::fs::create_dir(&path).expect("a directory");
        assert!(stage().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
