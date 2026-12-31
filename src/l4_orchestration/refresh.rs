//! `ae refresh <session> [agent]`: give one seat its current instructions and
//! keep its conversation.
//!
//! A proved caller ends the idle start of a seat whose instructions are stale
//! or not proved, ae resumes the exact conversation with the current launch
//! text, and compacts that same start after a checkpoint. Only the vendor's own
//! record of the compaction makes the seat current. Every step past the stop
//! has a journal row, and nothing is tried twice.

mod run_steps;
mod seat;
mod site;

pub(crate) use seat::look_at;

use crate::error::Result;
use crate::inventory::ServerId;
use crate::refresh_facts::{Refusal, Refused};
use crate::relay::{Dispatcher, SeatClass};
use crate::time::Timestamp;
use crate::tmux::ObservedViewer;
use crate::tracked::{self, Dispatch};
use std::io::Write;
use std::path::Path;

pub(crate) const REFRESH_USAGE: &str = "Usage: ae refresh <session> [agent] [--expect-uuid <uuid>]";

const EXIT_FAILED: u8 = 1;
const EXIT_USAGE: u8 = 2;

/// What the words after `ae refresh` ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ask {
    session: String,
    /// `None` is the `main` seat.
    agent: Option<String>,
    /// The canonical uuid the session must have.
    expect: Option<String>,
}

/// `None` is a usage error.
fn parse(tail: &[String]) -> Option<Ask> {
    let mut names = Vec::new();
    let mut expect = None;
    let mut words = tail.iter();
    while let Some(word) = words.next() {
        if word == "--expect-uuid" {
            let uuid = crate::archive::canonical_uuid(words.next()?);
            if uuid.is_empty() || expect.replace(uuid).is_some() {
                return None;
            }
        } else if word.starts_with('-') || word.is_empty() {
            return None;
        } else {
            names.push(word.clone());
        }
    }
    let mut names = names.into_iter();
    let ask = Ask {
        session: names.next()?,
        agent: names.next(),
        expect,
    };
    names.next().is_none().then_some(ask)
}

/// Who runs the verb.
enum Caller {
    Human,
    Orchestrator(Dispatcher),
}

impl Caller {
    fn actor(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Orchestrator(_) => tracked::ORCHESTRATOR_DISPLAY,
        }
    }
}

/// The pane that runs the verb and its server, `None` outside tmux, or why it
/// could not be read.
type Seen = std::result::Result<Option<(ObservedViewer, ServerId)>, &'static str>;

/// A plain shell, or a pane that is no seat, is the human. The proved
/// orchestrator seat may ask too. Every other seat may not, the target
/// included.
fn caller(root: &Path, seen: Seen) -> std::result::Result<Caller, Refused> {
    let refuse = |detail: String| Err(Refused::new(Refusal::Caller, detail));
    let (viewer, server) = match seen {
        Ok(Some(seen)) => seen,
        Ok(None) => return Ok(Caller::Human),
        Err(why) => return refuse(why.to_owned()),
    };
    let pane = crate::doors::calling_pane_id().unwrap_or_default();
    match crate::relay::seat_class(root, &viewer, &server, &pane) {
        SeatClass::Dispatcher(seat) => Ok(Caller::Orchestrator(seat)),
        SeatClass::Unproven(why) => refuse(format!(
            "this pane is in the orchestrator's session, but {why}"
        )),
        SeatClass::Ordinary(seen) if seen.slot.as_deref().is_none_or(str::is_empty) => {
            Ok(Caller::Human)
        }
        SeatClass::Ordinary(_) => refuse(
            "a seat does not refresh a seat; the owner runs it from a shell outside every seat"
                .to_owned(),
        ),
    }
}

/// Run the verb for the caller that `seen` observes. Exit 0 only for a proved
/// refresh.
pub(crate) fn run(
    root: &Path,
    tail: &[String],
    seen: impl FnOnce() -> Seen,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8> {
    let began = Timestamp::now();
    let Some(ask) = parse(tail) else {
        writeln!(err, "{REFRESH_USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    let caller = match caller(root, seen()) {
        Ok(caller) => caller,
        Err(refused) => return refuse(&refused, err),
    };
    let dispatch = match &caller {
        Caller::Human => None,
        Caller::Orchestrator(seat) => {
            let dispatch = dispatch_of(root, seat, &ask);
            if let Err(why) = dispatch.request() {
                let detail = format!("ae could not record this dispatch: {why}");
                return refuse(&Refused::new(Refusal::Caller, detail), err);
            }
            Some(dispatch)
        }
    };
    let bound = dispatch.is_some();
    // Progress is live and best effort. Hold the final report until the
    // dispatch result is written, even when a caller closed either stream.
    let (mut held_out, mut held_err) = (Vec::new(), Vec::new());
    let ended = run_steps::refresh(
        root,
        &ask,
        (caller.actor(), bound),
        began,
        err,
        &mut held_out,
        &mut held_err,
    );
    let code = *ended.as_ref().unwrap_or(&EXIT_FAILED);
    if let Some(dispatch) = &dispatch
        && let Err(why) = dispatch.result(&tracked::dispatch_outcome(code))
    {
        writeln!(
            held_err,
            "Warning: ae could not record the dispatch result in the orchestrator's journal ({why})."
        )?;
    }
    err.write_all(&held_err)?;
    crate::error::with_status(code, out.write_all(&held_out))?;
    ended
}

fn refuse(refused: &Refused, err: &mut impl Write) -> Result<u8> {
    writeln!(err, "{}", refused.line())?;
    Ok(EXIT_FAILED)
}

/// The orchestrator's audit of this refresh, not written yet.
fn dispatch_of(root: &Path, seat: &Dispatcher, ask: &Ask) -> Dispatch {
    let target = match &ask.agent {
        Some(agent) => format!("{}:{agent}", ask.session),
        None => ask.session.clone(),
    };
    Dispatch {
        dir: seat.dir.clone(),
        session: seat.session.clone(),
        uuid: seat.uuid.clone(),
        slot: seat.slot.clone(),
        pane: seat.pane.clone(),
        server: seat.server.clone(),
        reference: Dispatch::reference(Timestamp::now(), crate::seatcompact_run::entropy()),
        verb: "refresh",
        target,
        target_session: ask.session.clone(),
        target_uuid: seat::recorded_uuid(root, &ask.session),
        owner_input: None,
        requested: false,
    }
}

#[cfg(test)]
mod tests;
