//! `ae compact [name]`: R7 gate, R2 checkpoint, R10 dispatch, 4a audit, P1 report.
//! One nonblocking run lock, no run state (R1); spawned skipped (R3); own
//! checkpoints cancelled, foreign refused (R4). The paste is VERBATIM (no marker:
//! `/` must lead). The ref is pre-computed; the R10 call is MATCHED, never `?`.

use crate::deliver::{self, GuardedRequest};
use crate::error::Result;
use crate::lifecycle;
use crate::meta::{self, Meta};
use crate::seatcompact::{self, GapLeg, Gate, Mode, Observation, Outcome, Sample, Verdict, Watch};
use crate::state;
use crate::store;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use crate::tracked;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

/// The run lock, held whole-run, never unlinked or written into.
pub(crate) const LOCK_NAME: &str = "seatcompact.lock";
/// The bounded settle between a dispatch and the next seat's first step.
pub(crate) const SEAT_SETTLE: Duration = Duration::from_mins(1);
/// The checkpoint-wait poll, and the gap between two observation samples.
const WAIT_POLL: Duration = Duration::from_secs(2);
/// The observation's polling budget: checked between samples, never a wall.
const OBSERVE_CEILING: Duration = Duration::from_mins(10);
/// How long a refresh looks for the idle frame once the record is there.
const RECORDED_CEILING: Duration = Duration::from_mins(2);
/// The R13 actor namespace this verb opens checkpoint requests as.
pub(crate) const ACTOR_PREFIX: &str = "ae:seats:";
/// The skip word for a checkpoint that never closed.
const CHECKPOINT_TIMEOUT: &str = "checkpoint timeout";

/// Run the verb over the session `name` under `root`.
pub(crate) fn run(
    root: &Path,
    name: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8> {
    let dir = crate::inventory::Roots::under(root).sessions().join(name);
    let lock_path = dir.join(LOCK_NAME);
    let _held = match store::lock(&lock_path, Duration::ZERO) {
        Ok(held) => held,
        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
            writeln!(
                err,
                "another ae compact holds {}",
                seatcompact::cell(&lock_path.to_string_lossy())
            )?;
            return Ok(state::EXIT_FAILED);
        }
        Err(why) => {
            // The lockpath refusal embeds the RAW path; print the projected
            // path plus the leg it names, never the raw bytes.
            let raw = why.to_string();
            let path_text = lock_path.to_string_lossy();
            let leg = raw.strip_prefix(path_text.as_ref()).unwrap_or(raw.as_str());
            writeln!(err, "ae compact: {}{leg}", seatcompact::cell(&path_text))?;
            return Ok(state::EXIT_FAILED);
        }
    };
    let meta_bytes = meta::read_bytes(&dir).unwrap_or_default();
    let uuid = session_uuid_of(&meta_bytes);
    if uuid.is_empty() {
        writeln!(
            err,
            "ae compact: session '{name}' records no session id — refresh or migrate the session, then retry"
        )?;
        return Ok(state::EXIT_FAILED);
    }
    let actor = format!("{ACTOR_PREFIX}{uuid}");
    // The seat running this verb cannot answer its own checkpoint: its tool is
    // blocked on the run. A caller ae cannot place is never guessed at.
    let caller = tracked::observe_caller(&dir).ok();
    let storage = store::open(&dir);
    for line in seatcompact::audit_warning(&storage.complete_records(), &actor, Timestamp::now()) {
        writeln!(err, "{line}")?;
    }
    let run = tracked::request_id("seats", Timestamp::now(), entropy());
    append(
        &storage,
        &seatcompact::run_record(Timestamp::now(), &actor, &run, seatcompact::RUN_START),
    )?;
    let text = String::from_utf8_lossy(&meta_bytes).into_owned();
    let parsed = Meta::parse(&text);
    let roster = parsed.roster();
    let mut outcomes: Vec<SeatOutcome> = Vec::new();
    let total = roster.len();
    for (index, entry) in roster.iter().enumerate() {
        let started = Instant::now();
        let who = Who {
            root,
            name,
            dir: &dir,
            actor: &actor,
        };
        let mut seat = run_seat(who, caller.as_ref(), entry, None, err)?;
        let dispatched = settle_seat(&storage, who, &run, &mut seat, None)?;
        seat.elapsed = i64::try_from(started.elapsed().as_secs()).unwrap_or(i64::MAX);
        outcomes.push(seat);
        if dispatched && index + 1 < total {
            std::thread::sleep(SEAT_SETTLE);
        }
    }
    append(
        &storage,
        &seatcompact::run_record(Timestamp::now(), &actor, &run, seatcompact::RUN_END),
    )?;
    let lines: Vec<seatcompact::SeatLine<'_>> = outcomes
        .iter()
        .map(|seat| seatcompact::SeatLine {
            slot: &seat.slot,
            tool: &seat.tool,
            gate: seat.gate,
            outcome: &seat.outcome,
            elapsed: seat.elapsed,
            earlier_checkpoint: None,
            observation: seat.observation.as_ref(),
        })
        .collect();
    let code = seatcompact::exit_code(&lines);
    crate::error::with_status(code, write!(out, "{}", seatcompact::report(&lines)))?;
    Ok(code)
}

/// Whose compaction a seat's turn belongs to.
#[derive(Clone, Copy)]
struct Who<'a> {
    root: &'a Path,
    name: &'a str,
    dir: &'a Path,
    actor: &'a str,
}

/// Asks whether the vendor recorded the compaction; only a refresh can.
type Recorded<'a> = Option<&'a mut dyn FnMut() -> bool>;

/// Record the turn of `seat`, and watch the seat when it was dispatched.
/// Returns whether it was.
fn settle_seat(
    storage: &store::SessionStore,
    who: Who<'_>,
    run: &str,
    seat: &mut SeatOutcome,
    recorded: Recorded<'_>,
) -> Result<bool> {
    append(
        storage,
        &seatcompact::seat_record(&seatcompact::SeatRecord {
            ts: Timestamp::now(),
            actor: who.actor,
            run,
            request: &seat.request,
            slot: &seat.slot,
            session: who.name,
            outcome: &seat.outcome,
            sanitized: seat.sanitized,
        }),
    )?;
    let dispatched = matches!(seat.outcome, Outcome::Dispatched { .. });
    if dispatched {
        watch_dispatched(storage, who.dir, who.actor, run, who.name, seat, recorded)?;
    }
    Ok(dispatched)
}

/// How the compaction of one named seat ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OneSeat {
    /// The seat never closed its checkpoint, so nothing was pasted.
    NoCheckpoint,
    /// The command did not provably reach the seat, for this reason.
    NotDispatched(String),
    /// The compact command was pasted and may still be in the box.
    UnsentCommand {
        reason: String,
        lost: Option<String>,
    },
    /// The command went in, and this is what the seat showed then.
    Watched(Observation),
}

/// The one seat a refresh compacts, and what the refresh asks about it.
pub(crate) struct One<'a> {
    pub(crate) slot: &'a str,
    pub(crate) launch: &'a str,
    /// Proves the seat that a name resolved to: asked of the seat that both the
    /// checkpoint request and the command go to, and under the pane's send-lock
    /// before every key of the request.
    pub(crate) exact: tracked::Exact<'a>,
    /// Waits, under no lock of a delivery, for the end of the turn in which the
    /// seat closed its checkpoint: `false` starts no delivery.
    pub(crate) rest: &'a mut dyn FnMut() -> bool,
    /// Judges the seat under the pane's send-lock and the lifecycle lock, right
    /// before the paste of the command: `false` pastes nothing.
    pub(crate) last_word: &'a mut dyn FnMut() -> bool,
}

/// Checkpoint and compact the seat `one` for the refresh `run`, spawned or not.
/// The caller holds [`LOCK_NAME`]. A yes of `recorded` only shortens the watch.
pub(crate) fn run_one(
    root: &Path,
    name: &str,
    run: &str,
    one: One<'_>,
    recorded: &mut dyn FnMut() -> bool,
    err: &mut impl Write,
) -> Result<OneSeat> {
    let slot = one.slot;
    let dir = crate::inventory::Roots::under(root).sessions().join(name);
    let bytes = meta::read_bytes(&dir).unwrap_or_default();
    let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
    let Some(entry) = parsed.roster().iter().find(|entry| entry.slot == slot) else {
        return Ok(OneSeat::NotDispatched("the seat is gone".to_owned()));
    };
    let actor = format!("{ACTOR_PREFIX}{}", session_uuid_of(&bytes));
    let who = Who {
        root,
        name,
        dir: &dir,
        actor: &actor,
    };
    let mut seat = run_seat(who, None, entry, Some(one), err)?;
    let settled = settle_seat(&store::open(&dir), who, run, &mut seat, Some(recorded));
    // A lost audit row does not undo a paste. A held request, unlike the
    // command, has its own opening row and may already have an answer.
    if matches!(&seat.outcome, Outcome::NotDispatched { reason, .. } if reason != seatcompact::PASTE_HELD)
    {
        return Ok(OneSeat::UnsentCommand {
            reason: seat.outcome.word(),
            lost: settled.err().map(|why| why.to_string()),
        });
    }
    if settled? {
        let seen = seat
            .observation
            .unwrap_or_else(|| Observation::unobserved(seatcompact::BASELINE_UNKNOWN));
        return Ok(OneSeat::Watched(seen));
    }
    Ok(if seat.outcome.reason() == Some(CHECKPOINT_TIMEOUT) {
        OneSeat::NoCheckpoint
    } else {
        OneSeat::NotDispatched(seat.outcome.word())
    })
}

/// Watch one dispatched seat and record what was seen. The dispatch record is
/// already durable: a run killed while it watches leaves today's one-note
/// trail, never an observed line.
fn watch_dispatched(
    storage: &store::SessionStore,
    dir: &Path,
    actor: &str,
    run: &str,
    name: &str,
    seat: &mut SeatOutcome,
    recorded: Recorded<'_>,
) -> Result<()> {
    let seen = seat.watched.take().map_or_else(
        || Observation::unobserved(seatcompact::BASELINE_UNKNOWN),
        |watched| observe(dir, &watched, recorded),
    );
    append(
        storage,
        &seatcompact::observed_record(&seatcompact::ObservedRecord {
            ts: Timestamp::now(),
            actor,
            run,
            request: &seat.request,
            slot: &seat.slot,
            session: name,
            observation: &seen,
        }),
    )?;
    seat.observation = Some(seen);
    Ok(())
}

/// One seat's turn.
struct SeatOutcome {
    slot: String,
    tool: String,
    gate: Gate,
    outcome: Outcome,
    elapsed: i64,
    request: String,
    sanitized: usize,
    watched: Option<Watched>,
    observation: Option<Observation>,
}

/// Gate, checkpoint, dispatch for one seat: every arm advances or skips.
#[allow(
    clippy::too_many_lines,
    reason = "the seat pipeline, one arm per step; splitting it would scatter the order R1 pins"
)]
fn run_seat(
    who: Who<'_>,
    caller: Option<&tracked::IdentityTriple>,
    entry: &meta::RosterEntry,
    mut one: Option<One<'_>>,
    err: &mut impl Write,
) -> Result<SeatOutcome> {
    let Who {
        root,
        name,
        dir,
        actor,
    } = who;
    let binary = entry.binary.clone().unwrap_or_default();
    let tool = ToolKind::from_binary_name(&binary);
    let adapter = tool.adapter();
    let spec = adapter.compact;
    let gate = seatcompact::classify(
        spec,
        adapter.input.model,
        // A refresh names its one seat, so a spawned one is meant.
        one.is_none() && entry.slot.starts_with("spawned."),
    );
    let mut seat = SeatOutcome {
        slot: entry.slot.clone(),
        tool: adapter.name.to_owned(),
        gate,
        outcome: Outcome::skipped(""),
        elapsed: 0,
        request: String::new(),
        sanitized: 0,
        watched: None,
        observation: None,
    };
    let mode = match gate {
        Gate::Admit(mode) => mode,
        Gate::Refuse { reason, .. } => {
            seat.outcome = Outcome::skipped(reason);
            return Ok(seat);
        }
    };
    let Ok((resolved, server)) = tracked::resolve_on(&entry.name, name, dir) else {
        seat.outcome = Outcome::identity_gap(GapLeg::Unreadable);
        return Ok(seat);
    };
    if one
        .as_ref()
        .is_some_and(|one| (one.exact)(&server, &resolved).is_err())
    {
        seat.outcome = Outcome::identity_gap(GapLeg::Mismatch);
        return Ok(seat);
    }
    let triple = match tracked::observe_triple(&server, &resolved.pane, dir) {
        Ok(triple) => triple,
        Err(gap) => {
            seat.outcome = Outcome::identity_gap(observe_leg(gap));
            return Ok(seat);
        }
    };
    if caller.is_some_and(|caller| tracked::caller_matches_live(caller, &triple)) {
        seat.outcome = Outcome::skipped(seatcompact::INITIATING_SEAT);
        return Ok(seat);
    }
    let storage = store::open(dir);
    let session_id = crate::meta::session_id_in(dir);
    let key = crate::events::SessionKey::new(name, &session_id);
    cancel_own_pending(&storage, actor, &entry.slot, key)?;
    let goal = storage.goal()?.unwrap_or_default();
    let memo = storage.memo_bytes_or_empty();
    let states = crate::requests::states_in(&storage.complete_records(), key);
    let refs = open_refs(&states, &entry.slot, key);
    let prepared =
        match crate::sanitize::prepare_body(&goal, latest_decision(&memo), &entry.name, &refs) {
            Ok(prepared) => prepared,
            Err(field) => {
                seat.outcome = Outcome::skipped(&format!("record not utf-8: {}", field.name()));
                return Ok(seat);
            }
        };
    seat.sanitized = prepared.sanitized;
    // The ref the open below WILL mint: `request_id` is deterministic over
    // the `(now, entropy)` this caller supplies.
    let now = Timestamp::now();
    let entropy = entropy();
    let expected = tracked::request_id(tracked::Kind::Ask.id_prefix(), now, entropy);
    let boundary = storage.complete_records().len();
    let baseline = memo.len();
    let body = compose_body(&expected, &prepared, baseline, &triple, dir);
    let sender = tracked::Sender {
        display: actor.to_owned(),
        slot: String::new(),
        session: String::new(),
    };
    let mut sink = Vec::new();
    let code = tracked::run_carried(
        tracked::Kind::Ask,
        dir,
        &[entry.name.clone(), body],
        Some(&sender),
        name,
        now,
        entropy,
        Duration::ZERO,
        tracked::Extra::default(),
        tracked::Carried {
            expect: Ok(one.as_ref().map(|one| (one.slot, one.launch))),
            exact: one.as_ref().map(|one| one.exact),
            ..tracked::Carried::default()
        },
        &mut sink,
        err,
    )?;
    if code != 0 {
        if tracked::opening_in(dir, &expected).is_some_and(|ask| {
            ask.action == "ask"
                && ask.actor == actor
                && ask.unverifiable.as_deref() == Some(tracked::PASTE_HELD)
        }) {
            seat.outcome = Outcome::NotDispatched {
                reason: seatcompact::PASTE_HELD.to_owned(),
                pane: Some(resolved.pane),
            };
            return Ok(seat);
        }
        // The pane was resolvable moments ago; a refusal past that is
        // occupancy unless liveness now proves death.
        seat.outcome =
            match deliver::observe_pane_liveness(&server, dir, &resolved.pane, &resolved.slot) {
                deliver::PaneLiveness::Dead => Outcome::skipped(seatcompact::DEAD),
                deliver::PaneLiveness::Alive
                | deliver::PaneLiveness::Unproven
                | deliver::PaneLiveness::Obscured => Outcome::skipped(seatcompact::BUSY),
            };
        return Ok(seat);
    }
    let found = crate::requests::states(&storage.complete_records())
        .into_iter()
        .find(|req| {
            req.id == expected.as_bytes() && req.status == crate::requests::Status::Pending
        });
    let Some(opened) = found else {
        writeln!(
            err,
            "ae compact: checkpoint {expected} is unrecorded — seat left alone"
        )?;
        seat.outcome = Outcome::skipped(CHECKPOINT_TIMEOUT);
        return Ok(seat);
    };
    seat.request.clone_from(&expected);
    let to_slot = opened.to_slot.value().unwrap_or_default();
    let to_session = opened.to_session.value().unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(crate::compact::DEFAULT_HANDOVER_SECS);
    let facts = wait_for_facts(
        dir, &expected, to_slot, to_session, &opened.to, boundary, baseline, deadline,
    );
    let Some((reply, memo_caller)) = facts else {
        seat.outcome = Outcome::skipped(CHECKPOINT_TIMEOUT);
        return Ok(seat);
    };
    // The delivery has a wait and an Enter for staged text of its own, before
    // it asks the last word, so a seat that is not at rest never gets there.
    if one.as_mut().is_some_and(|one| !(one.rest)()) {
        seat.outcome = Outcome::skipped(seatcompact::BUSY);
        return Ok(seat);
    }
    let paste = dispatch_text(mode, spec, &expected);
    let request = GuardedRequest {
        dir,
        server: &server,
        pane: &resolved.pane,
        pane_slot: &resolved.slot,
        target_session: name,
        own_session: name,
        model: adapter.input.model,
        text: &paste,
        defer: deliver::DEFAULT_DEFER,
    };
    let carried = Carried {
        slot: entry.slot.clone(),
        session: name.to_owned(),
        uuid: session_uuid_of(&meta::read_bytes(dir).unwrap_or_default()),
        reply,
        memo: memo_caller,
    };
    // The baseline is the LAST read before the paste: taken inside the proof,
    // after the quiet wait, under the send-lock and the lifecycle lock, then
    // proven again, so a seat that changed between the two is refused before
    // any byte reaches it. Only a proof that passed hands the baseline out.
    let mut pre = None;
    // MATCHED into the vocabulary, never `?`: `EnterFailed` is an outcome.
    let dispatch = deliver::deliver_guarded(&request, || {
        let guard = lifecycle::lock(root, name).map_err(|_| deliver::Leg::LifecycleLocked)?;
        let Some(seen) = crate::transport::observe_viewer(&server, &resolved.pane) else {
            return Err(deliver::Leg::Unreadable);
        };
        judge_viewer(&seen, &resolved.pane, &carried)?;
        let mut taken = take_baseline(dir, (&server, name), &resolved.pane, &entry.slot, tool);
        let viewer = crate::transport::observe_viewer(&server, &resolved.pane)
            .ok_or(deliver::Leg::Unreadable)
            .and_then(|seen| judge_viewer(&seen, &resolved.pane, &carried));
        let reread = post_proof(
            viewer,
            &taken.rows,
            incarnation(dir, &entry.slot),
            taken.hold.as_ref().ok().map(store::StampHold::matches),
        )?;
        if !reread {
            taken.rows = Err(RowGap::Unreadable);
        }
        if one.as_mut().is_some_and(|one| !(one.last_word)()) {
            return Err(deliver::Leg::Mismatch);
        }
        pre = Some(taken);
        Ok(guard)
    });
    seat.outcome = dispatch_outcome(dispatch, &request);
    // Only a dispatch is watched; every other outcome drops the held stamp here.
    if matches!(seat.outcome, Outcome::Dispatched { .. }) {
        seat.watched = pre.map(|baseline| Watched {
            server,
            pane: resolved.pane,
            pane_slot: resolved.slot,
            tool,
            carried,
            baseline,
        });
    }
    Ok(seat)
}

/// Match the guarded result once both locks have dropped.
fn dispatch_outcome(
    dispatch: std::result::Result<deliver::Outcome, deliver::EnterFailed>,
    request: &GuardedRequest<'_>,
) -> Outcome {
    let pane = request.pane;
    match dispatch {
        // A dialog can hide the paste before an Enter or a retry.
        // A later empty box cannot prove dispatch.
        Ok(deliver::Outcome::Held) => Outcome::NotDispatched {
            reason: seatcompact::PROMPT_HOLD.to_owned(),
            pane: Some(pane.to_owned()),
        },
        // A RAW staged read is settled before it is called staged: only a box
        // positively still holding the paste is `staged text` (#151).
        Ok(deliver::Outcome::Sent(deliver::SubmitState::StillStaged)) => {
            let state = deliver::settle_staged(request.server, pane, request.model, request.text);
            Outcome::from_verdict(Verdict::State(state), pane)
        }
        Ok(deliver::Outcome::Sent(state)) => Outcome::from_verdict(Verdict::State(state), pane),
        Ok(deliver::Outcome::Skipped(leg)) => skipped_leg(leg),
        Err(deliver::EnterFailed) => Outcome::from_verdict(Verdict::EnterFailed, pane),
    }
}

/// The seat's incarnation rows (plan §3 I0), as [`seatcompact::incarnation`]
/// reads them.
type Rows = seatcompact::Incarnation;

/// Why the incarnation rows cannot serve as a guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowGap {
    /// The meta could not be read at all.
    Unreadable,
    /// The meta was read and its rows are damage (see
    /// [`seatcompact::incarnation`]): never guessed past.
    Unusable,
}

/// What the proof read under both locks: the frame the dispatch must change,
/// the held launch stamp and the seat's meta rows.
struct Baseline {
    frame: Option<crate::harness_state::FrameReading>,
    hold: std::result::Result<store::StampHold, store::StampGap>,
    rows: std::result::Result<Rows, RowGap>,
}

/// A dispatched seat's watch: where to read it and what it must still be.
struct Watched {
    server: crate::inventory::ServerId,
    pane: String,
    pane_slot: String,
    tool: ToolKind,
    carried: Carried,
    baseline: Baseline,
}

/// Take the baseline in the plan's order: the incarnation rows, the stamp
/// hold, then the one capture they bracket.
fn take_baseline(
    dir: &Path,
    (server, session): (&crate::inventory::ServerId, &str),
    pane: &str,
    slot: &str,
    tool: ToolKind,
) -> Baseline {
    let rows = incarnation(dir, slot);
    let hold = store::open(dir)
        .stamp_node()
        .and_then(store::StampNode::open);
    let seat = crate::autotrust::SampleSeat {
        server,
        pane,
        dir,
        session,
        slot,
        tool,
    };
    let frame =
        crate::autotrust::seat_sample(&seat, || crate::transport::capture_pane(server, pane))
            .and_then(|(capture, release)| {
                crate::harness_state::read_frame_seat(&capture, tool, &release)
            });
    Baseline { frame, hold, rows }
}

/// The proof's second half, under both locks and before the paste. The
/// viewer is judged again by the landed proof's own rule. Only a guard the
/// baseline HAD is proven again, and only PROVEN drift refuses: rows that read
/// differently, or read as damage where they were usable, and a held stamp
/// that no longer matches, as `Mismatch`. Everything unproven refuses
/// nothing: a guard the baseline never had, and rows that could not be read
/// again — `Ok(false)`, the dispatch goes ahead and its observation ends.
fn post_proof(
    viewer: std::result::Result<(), deliver::Leg>,
    held: &std::result::Result<Rows, RowGap>,
    now: std::result::Result<Rows, RowGap>,
    stamp: Option<bool>,
) -> std::result::Result<bool, deliver::Leg> {
    viewer?;
    if stamp == Some(false) {
        return Err(deliver::Leg::Mismatch);
    }
    let Ok(held) = held else {
        return Ok(true);
    };
    match now {
        Ok(now) if now == *held => Ok(true),
        Ok(_) | Err(RowGap::Unusable) => Err(deliver::Leg::Mismatch),
        Err(RowGap::Unreadable) => Ok(false),
    }
}

/// Watch one dispatched seat until two new idle frames, a guard, or the
/// ceiling. A tool whose frame is not modelled, a guard the baseline could
/// not take and a baseline no grammar recognized end at once.
fn observe(dir: &Path, watched: &Watched, recorded: Recorded<'_>) -> Observation {
    if !crate::harness_state::observable(watched.tool) {
        return Observation::unobserved(seatcompact::FRAME_NOT_MODELLED);
    }
    let rows = match &watched.baseline.rows {
        Ok(rows) => rows,
        Err(RowGap::Unusable) => return Observation::unobserved(seatcompact::GUARD_UNAVAILABLE),
        Err(RowGap::Unreadable) => return Observation::identity_gap(GapLeg::Unreadable),
    };
    let hold = match &watched.baseline.hold {
        Ok(hold) => hold,
        Err(store::StampGap::Unavailable | store::StampGap::Absent) => {
            return Observation::unobserved(seatcompact::GUARD_UNAVAILABLE);
        }
        Err(store::StampGap::Unreadable) => return Observation::identity_gap(GapLeg::Unreadable),
    };
    let watch = match Watch::new(watched.baseline.frame.clone()) {
        Ok(watch) => watch,
        Err(end) => return end,
    };
    watch_until(
        watch,
        Instant::now() + OBSERVE_CEILING,
        Instant::now,
        || std::thread::sleep(WAIT_POLL),
        || sample(dir, watched, hold, rows),
        recorded,
    )
}

/// Feed samples until the watch ends or the ceiling passes. The ceiling is
/// read after every wait AND after every sample, so a sample that finished
/// at or past it is never accepted, however idle it read. After a yes of
/// `recorded` at most [`RECORDED_CEILING`] is left, and never more than before.
fn watch_until(
    mut watch: Watch,
    mut ceiling: Instant,
    mut now: impl FnMut() -> Instant,
    mut wait: impl FnMut(),
    mut sample: impl FnMut() -> Sample,
    mut recorded: Recorded<'_>,
) -> Observation {
    loop {
        wait();
        if now() >= ceiling {
            break;
        }
        let taken = sample();
        if now() >= ceiling {
            break;
        }
        if let Some(end) = watch.feed(taken) {
            return end;
        }
        if let Some(ask) = recorded.as_mut() {
            if ask() {
                recorded = None;
                ceiling = ceiling.min(now() + RECORDED_CEILING);
            }
            if now() >= ceiling {
                break;
            }
        }
    }
    Observation::unobserved(seatcompact::TIMEOUT)
}

/// One sample: the guards, liveness, one capture, then the guards again, so
/// a frame is judged only when the same seat was proven on both sides of it.
fn sample(dir: &Path, watched: &Watched, hold: &store::StampHold, rows: &Rows) -> Sample {
    if let Some(end) = guard(dir, watched, hold, rows) {
        return Sample::Ended(end);
    }
    match deliver::observe_pane_liveness(&watched.server, dir, &watched.pane, &watched.pane_slot) {
        deliver::PaneLiveness::Dead => {
            return Sample::Ended(Observation::unobserved(seatcompact::DEAD));
        }
        deliver::PaneLiveness::Unproven | deliver::PaneLiveness::Obscured => return Sample::Blind,
        deliver::PaneLiveness::Alive => {}
    }
    let seat = crate::autotrust::SampleSeat {
        server: &watched.server,
        pane: &watched.pane,
        dir,
        session: &watched.carried.session,
        slot: &watched.pane_slot,
        tool: watched.tool,
    };
    let Some((capture, release)) = crate::autotrust::seat_sample(&seat, || {
        crate::transport::capture_pane(&watched.server, &watched.pane)
    }) else {
        return Sample::Blind;
    };
    if let Some(end) = guard(dir, watched, hold, rows) {
        return Sample::Ended(end);
    }
    Sample::Frame(crate::harness_state::read_frame_seat(
        &capture,
        watched.tool,
        &release,
    ))
}

/// The identity guards after the dispatch: the viewer proof, then the seat's
/// rows and the held stamp — any change there means some launch happened.
fn guard(
    dir: &Path,
    watched: &Watched,
    hold: &store::StampHold,
    rows: &Rows,
) -> Option<Observation> {
    let Some(seen) = crate::transport::observe_viewer(&watched.server, &watched.pane) else {
        return Some(Observation::identity_gap(GapLeg::Unreadable));
    };
    if let Err(leg) = judge_viewer(&seen, &watched.pane, &watched.carried) {
        return Some(Observation::identity_gap(viewer_leg(leg)));
    }
    match incarnation(dir, &watched.carried.slot) {
        Err(RowGap::Unreadable) => Some(Observation::identity_gap(GapLeg::Unreadable)),
        Ok(now) if now == *rows && hold.matches() => None,
        Ok(_) | Err(RowGap::Unusable) => Some(Observation::unobserved(seatcompact::RELAUNCHED)),
    }
}

/// The viewer proof's four legs onto the gap vocabulary.
fn viewer_leg(leg: deliver::Leg) -> GapLeg {
    match leg {
        deliver::Leg::Vacant => GapLeg::Vacant,
        deliver::Leg::Mismatch => GapLeg::Mismatch,
        deliver::Leg::Live => GapLeg::Live,
        deliver::Leg::Unreadable
        | deliver::Leg::Dead
        | deliver::Leg::Busy { .. }
        | deliver::Leg::TargetLocked
        | deliver::Leg::LifecycleLocked
        | deliver::Leg::PasteFailed => GapLeg::Unreadable,
    }
}

/// The seat's incarnation rows from its meta NOW: an unreadable meta and
/// damaged rows are two different gaps.
fn incarnation(dir: &Path, slot: &str) -> std::result::Result<Rows, RowGap> {
    let bytes = meta::read_bytes(dir).map_err(|_| RowGap::Unreadable)?;
    seatcompact::incarnation(&bytes, slot).ok_or(RowGap::Unusable)
}

/// The exact dispatch text one admitted seat receives: the R11 command leads
/// always — the provenance rule's ONE exception, because a slash command must
/// start with `/` — and the Guided arm adds the ref the seat just proved.
fn dispatch_text(mode: Mode, spec: crate::tool::CompactSpec, reference: &str) -> String {
    match (mode, spec) {
        // The board's reader recognizes exactly this rendering (`CompactSpec::is_guided_dispatch`).
        (Mode::Guided, spec @ crate::tool::CompactSpec::Guided { .. }) => spec
            .guided_dispatch_for(reference, &tracked::agent_command())
            .unwrap_or_default(),
        (Mode::Bare, crate::tool::CompactSpec::Bare { command }) => command.to_owned(),
        _ => String::new(), // The gate refused every `Unsupported` seat.
    }
}

/// Pre-lock facts for the under-lock proof (meta id carried; liveness re-taken).
struct Carried {
    slot: String,
    session: String,
    uuid: String,
    reply: tracked::IdentityTriple,
    memo: tracked::IdentityTriple,
}

/// Under-lock proof over one live viewer observation; each leg separately.
fn judge_viewer(
    seen: &crate::tmux::ObservedViewer,
    pane: &str,
    carried: &Carried,
) -> std::result::Result<(), deliver::Leg> {
    let live_uuid = match &seen.session_uuid {
        crate::tmux::OptionReading::Set(value) => {
            let canonical = crate::archive::canonical_uuid(value);
            if canonical.is_empty() {
                return Err(deliver::Leg::Mismatch);
            }
            canonical
        }
        crate::tmux::OptionReading::Vacant => return Err(deliver::Leg::Vacant),
        crate::tmux::OptionReading::Unknown => return Err(deliver::Leg::Unreadable),
    };
    if live_uuid != carried.uuid {
        return Err(deliver::Leg::Mismatch);
    }
    if seen.session.as_deref() != Some(carried.session.as_str())
        || seen.slot.as_deref() != Some(carried.slot.as_str())
    {
        return Err(deliver::Leg::Live);
    }
    let Some(server) = seen.socket_path.as_deref().filter(|path| !path.is_empty()) else {
        return Err(deliver::Leg::Unreadable);
    };
    let live = tracked::IdentityTriple {
        server: server.to_owned(),
        pane: pane.to_owned(),
        session_uuid: live_uuid,
    };
    if !tracked::caller_matches_live(&carried.reply, &live)
        || !tracked::caller_matches_live(&carried.memo, &live)
    {
        return Err(deliver::Leg::Live);
    }
    Ok(())
}

/// Pre-lock observation gap onto the four R1 legs (`Invalid` is `Mismatch`).
fn observe_leg(gap: tracked::CorrelationGap) -> GapLeg {
    match gap {
        tracked::CorrelationGap::Vacant => GapLeg::Vacant,
        tracked::CorrelationGap::Mismatch | tracked::CorrelationGap::Invalid => GapLeg::Mismatch,
        tracked::CorrelationGap::Unreadable
        | tracked::CorrelationGap::NoSession
        | tracked::CorrelationGap::MetaMissing
        | tracked::CorrelationGap::MetaNonregular
        | tracked::CorrelationGap::MetaUnreadable
        | tracked::CorrelationGap::MetaEmpty
        | tracked::CorrelationGap::MetaMalformed
        | tracked::CorrelationGap::MetaDuplicate => GapLeg::Unreadable,
    }
}

/// Guarded-operation skip onto the vocabulary (constants, never values).
fn skipped_leg(leg: deliver::Leg) -> Outcome {
    match leg {
        deliver::Leg::Dead => Outcome::skipped(seatcompact::DEAD),
        deliver::Leg::Busy { held } => {
            Outcome::skipped(&format!("{}: {}", seatcompact::BUSY, held.halves()))
        }
        deliver::Leg::TargetLocked => Outcome::skipped(seatcompact::TARGET_LOCKED),
        deliver::Leg::LifecycleLocked => Outcome::skipped(seatcompact::LIFECYCLE_LOCKED),
        deliver::Leg::PasteFailed => Outcome::skipped(seatcompact::PASTE_FAILED),
        deliver::Leg::Unreadable => Outcome::identity_gap(GapLeg::Unreadable),
        deliver::Leg::Vacant => Outcome::identity_gap(GapLeg::Vacant),
        deliver::Leg::Mismatch => Outcome::identity_gap(GapLeg::Mismatch),
        deliver::Leg::Live => Outcome::identity_gap(GapLeg::Live),
    }
}

/// Cancel this verb's OWN earlier pending checkpoints for the seat (opener
/// byte-equal to the R13 actor); any other opener is left alone.
fn cancel_own_pending(
    storage: &store::SessionStore,
    actor: &str,
    slot: &str,
    session: crate::events::SessionKey<'_>,
) -> Result<()> {
    for req in crate::requests::states(&storage.container()) {
        if req.status != crate::requests::Status::Pending
            || req.from.as_slice() != actor.as_bytes()
            || !req.sent_to(session, slot)
        {
            continue;
        }
        let opener = String::from_utf8_lossy(&req.from).into_owned();
        let reference = String::from_utf8_lossy(&req.id).into_owned();
        append(
            storage,
            &state::event_line(
                Timestamp::now(),
                &opener,
                "cancel",
                &reference,
                "withdrawn: superseded by a fresh seat-compact checkpoint",
            ),
        )?;
    }
    Ok(())
}

/// The seat's open request ids (pending, targets-or-sent by it), ledger-ordered.
fn open_refs<'a>(
    states: &'a [crate::requests::Request],
    slot: &str,
    session: crate::events::SessionKey<'_>,
) -> Vec<crate::sanitize::LedgerRef<'a>> {
    states
        .iter()
        .enumerate()
        .filter(|(_, req)| {
            req.status == crate::requests::Status::Pending
                && (req.sent_to(session, slot) || req.sent_by(session, slot))
        })
        .map(|(position, req)| crate::sanitize::LedgerRef {
            position,
            bytes: &req.id,
        })
        .collect()
}

/// Latest `decision` record bytes (last wins, as `brief` selects; byte-kept).
fn latest_decision(memo: &[u8]) -> &[u8] {
    let mut found: &[u8] = b"";
    for record in crate::memo::records(memo) {
        if record.topic == b"decision" {
            found = record.text;
        }
    }
    found
}

/// The checkpoint body: ref, baseline, target, both facts, `ae brief`
/// instruction (never `memo read`), budgeted goal/decision/ids. INPUT only.
fn compose_body(
    reference: &str,
    prepared: &crate::sanitize::PreparedBody,
    baseline: usize,
    triple: &tracked::IdentityTriple,
    dir: &Path,
) -> String {
    use crate::sanitize::{Budgeted, Field, NameStatus};
    use std::fmt::Write as _;
    let mut body = format!(
        "SEATS CHECKPOINT {reference} — prove durable state before ae compacts this seat.\n\
         1. {}/memo add --topic <yours> \"{reference} <must-re-read>\" (id FIRST, any topic).\n\
         2. Reply with the exact command at the end of this message.\n\
         3. After compaction, re-read `{} brief` (never `memo read`).\n\
         AE-SEATS-MEMO-BASELINE={baseline}\n\
         AE-SEATS-TARGET={}|{}|{}\n",
        dir.display(),
        tracked::agent_command(),
        triple.server,
        triple.pane,
        triple.session_uuid,
    );
    let seat = match &prepared.name {
        NameStatus::Rides(name) => name.clone(),
        NameStatus::Omitted => crate::sanitize::name_marker(),
    };
    let _ = writeln!(body, "\nSeat: {seat}");
    for (field, budgeted) in [
        (Field::Goal, &prepared.goal),
        (Field::Decision, &prepared.decision),
    ] {
        let title = match field {
            Field::Goal => "Goal",
            Field::Decision => "Latest decision checkpoint",
        };
        let text = match budgeted {
            Budgeted::Rides(text) if text.is_empty() => "(none)".to_owned(),
            Budgeted::Rides(text) => text.clone(),
            Budgeted::Omitted { over } => crate::sanitize::omit_marker(field, *over),
        };
        let _ = writeln!(body, "\n{title}:\n{text}");
    }
    let _ = writeln!(body, "\nOpen request ids involving this seat:");
    if prepared.ids.riding.is_empty() {
        let _ = writeln!(body, "(none)");
    }
    for id in &prepared.ids.riding {
        let _ = writeln!(body, "{id}");
    }
    if prepared.ids.invalid > 0 {
        let _ = writeln!(
            body,
            "{}",
            crate::sanitize::invalid_marker(prepared.ids.invalid)
        );
    }
    if prepared.ids.over_cap > 0 {
        let _ = writeln!(
            body,
            "{}",
            crate::sanitize::over_cap_marker(prepared.ids.over_cap)
        );
    }
    body
}

/// Wait for BOTH R2 facts: this ref's reply from the request's own target
/// slot, and the `to` author's memo event carrying the ref, backed by a
/// durable row after the baseline. `None` past the bound; the request stays
/// open. A caller field missing satisfies nothing.
#[allow(
    clippy::too_many_arguments,
    reason = "the waiter's question, spelled out rather than bundled"
)]
fn wait_for_facts(
    dir: &Path,
    id: &str,
    to_slot: &[u8],
    to_session: &[u8],
    to_display: &[u8],
    events_boundary: usize,
    memo_baseline: usize,
    deadline: Instant,
) -> Option<(tracked::IdentityTriple, tracked::IdentityTriple)> {
    let storage = store::open(dir);
    loop {
        let events = storage.container();
        if let Some(reply) = reply_fact(&events, id, to_slot, to_session)
            && let Some(memo) = memo_fact(
                &events,
                &storage.memo_bytes_or_empty(),
                events_boundary,
                memo_baseline,
                id.as_bytes(),
                to_display,
            )
        {
            return Some((reply, memo));
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(WAIT_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

/// One flat member present AND equal.
fn member_eq(line: &[u8], key: &str, want: &[u8]) -> bool {
    crate::event_text::member(line, key).value() == Some(want)
}

/// Whether `id` appears as a whole whitespace-delimited token.
fn has_token(bytes: &[u8], id: &[u8]) -> bool {
    !id.is_empty() && bytes.split(u8::is_ascii_whitespace).any(|word| word == id)
}

/// One caller field off an event, or `None` when it is missing or empty.
fn caller_field(line: &[u8], key: &str) -> Option<String> {
    let member = crate::event_text::member(line, key);
    let value = member.value().filter(|value| !value.is_empty())?;
    Some(String::from_utf8_lossy(value).into_owned())
}

/// The caller's incarnation off an event, or `None` when any caller field is
/// missing or empty.
fn caller_of(line: &[u8]) -> Option<tracked::IdentityTriple> {
    Some(tracked::IdentityTriple {
        server: caller_field(line, "caller_server")?,
        pane: caller_field(line, "caller_pane")?,
        session_uuid: caller_field(line, "caller_session_uuid")?,
    })
}

/// Fact A: this ref's `reply` from the request's own target slot+session.
fn reply_fact(
    events: &[u8],
    id: &str,
    to_slot: &[u8],
    to_session: &[u8],
) -> Option<tracked::IdentityTriple> {
    for raw in crate::event_text::read_lines(events) {
        let Some(line) = crate::event_text::event_line(raw) else {
            continue;
        };
        if member_eq(line, "action", b"reply")
            && member_eq(line, "ref", id.as_bytes())
            && member_eq(line, "actor_slot", to_slot)
            && member_eq(line, "actor_session", to_session)
            && let Some(caller) = caller_of(line)
        {
            return Some(caller);
        }
    }
    None
}

/// Fact B: the `to` author's memo EVENT (token in summary, past the open
/// boundary) AND its durable row past the memo baseline.
fn memo_fact(
    events: &[u8],
    memo: &[u8],
    events_boundary: usize,
    memo_baseline: usize,
    id: &[u8],
    to_display: &[u8],
) -> Option<tracked::IdentityTriple> {
    let tail = memo.get(memo_baseline..).unwrap_or_default();
    let row = crate::memo::records(tail)
        .any(|record| record.author == to_display && has_token(record.text, id));
    if !row {
        return None;
    }
    let mut offset = 0;
    for raw in crate::event_text::read_lines(events) {
        let start = offset;
        offset += raw.len() + 1;
        if start < events_boundary {
            continue;
        }
        let Some(line) = crate::event_text::event_line(raw) else {
            continue;
        };
        if member_eq(line, "action", b"memo")
            && member_eq(line, "actor", to_display)
            && crate::event_text::member(line, "summary")
                .value()
                .is_some_and(|summary| has_token(summary, id))
            && let Some(caller) = caller_of(line)
        {
            return Some(caller);
        }
    }
    None
}

/// Canonical meta `session_id`, or empty (as `reboot_actor` derives it).
fn session_uuid_of(meta: &[u8]) -> String {
    crate::archive::canonical_uuid(
        &meta::first_value(meta, "session_id")
            .map(|raw| String::from_utf8_lossy(raw).into_owned())
            .unwrap_or_default(),
    )
}

/// Append one audit line; a failure aborts the run (crash semantics).
fn append(storage: &store::SessionStore, line: &str) -> Result<()> {
    storage
        .append_event(line)
        .map_err(|why| std::io::Error::other(why.to_string()))?;
    Ok(())
}

/// Randomness for the checkpoint ref and the run id.
pub(crate) fn entropy() -> u64 {
    use std::hash::{BuildHasher as _, RandomState};
    RandomState::new().hash_one((std::process::id(), Timestamp::now().epoch()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_state::{FrameReading, HarnessState};
    use crate::inventory::ServerId;
    use crate::tmux::{ObservedViewer, OptionReading};
    use std::cell::Cell;

    const ID: &str = "ae-20260917T120000Z-abcdef01";
    const TO: &str = "cl:lead";
    const UUID: &str = "11111111-2222-3333-4444-555555555555";

    fn ev(base: &[(&str, &str)], caller: bool) -> Vec<u8> {
        let mut fields = base.to_vec();
        if caller {
            fields.extend([
                ("caller_server", "/sock"),
                ("caller_pane", "%1"),
                ("caller_session_uuid", UUID),
            ]);
        }
        let body: Vec<String> = fields
            .iter()
            .map(|(k, v)| format!("\"{k}\":\"{v}\""))
            .collect();
        format!("{{{}}}\n", body.join(",")).into_bytes()
    }

    fn reply(reference: &str, slot: &str, caller: bool) -> Vec<u8> {
        ev(
            &[
                ("action", "reply"),
                ("ref", reference),
                ("actor_slot", slot),
                ("actor_session", "s"),
            ],
            caller,
        )
    }

    /// The request of a refresh over a real pane: `exact` is asked of the seat
    /// that the name resolved to, and again under the send-lock.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes only its own scratch session"
    )]
    fn a_seat_that_is_no_longer_the_refreshed_one_gets_no_byte_of_the_request() {
        let rig = crate::transport::quietwd_spec::Rig::new("runone");
        let (_, _, pane) = rig.add_session("runone");
        // A Linux sh would stay as the parent, and a shell gets no request.
        rig.must(&["respawn-pane", "-k", "-t", &pane, "exec sleep 600"]);
        let began = std::time::Instant::now();
        let runs = || {
            rig.must(&[
                "display-message",
                "-p",
                "-t",
                &pane,
                "#{pane_current_command}",
            ])
        };
        while runs().trim() != "sleep" {
            assert!(began.elapsed().as_secs() < 20, "the pane runs {}", runs());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for (name, value) in [
            ("@ae_agent", "lead"),
            ("@ae_slot", "main"),
            ("@ae_session_uuid", UUID),
        ] {
            rig.must(&["set-option", "-p", "-t", &pane, name, value]);
        }
        rig.must(&["set-option", "-t", "=runone:", "@ae_session_uuid", UUID]);
        let root = rig.path("state");
        let dir = root.join("sessions").join("runone");
        std::fs::create_dir_all(&dir).expect("a session directory");
        let ServerId::Selected(crate::meta::Selector::Socket(socket)) = &rig.server else {
            panic!("the rig has a private socket");
        };
        let rows = format!(
            "session=runone\nsession_id={UUID}\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=lead\nagent_bin.main=claude\nlaunch_id.main=tok\n",
            socket.display()
        );
        std::fs::write(dir.join("meta"), rows).expect("a meta");
        // Another pane when the name resolves, and another start afterwards.
        for (passes, words) in [(0, "leads to another pane"), (1, "another process runs")] {
            let asked = std::cell::RefCell::new(Vec::new());
            let exact = |server: &ServerId, found: &tracked::Resolved| {
                assert_eq!(server, &rig.server);
                asked.borrow_mut().push(found.pane.clone());
                if asked.borrow().len() > passes {
                    Err(words.to_owned())
                } else {
                    Ok(())
                }
            };
            let mut judged = false;
            let mut last_word = || {
                judged = true;
                true
            };
            let one = One {
                slot: "main",
                launch: "tok",
                exact: &exact,
                rest: &mut || true,
                last_word: &mut last_word,
            };
            let mut err = Vec::new();
            let ended =
                run_one(&root, "runone", "run", one, &mut || false, &mut err).expect("an outcome");
            let said = String::from_utf8_lossy(&err).into_owned();
            assert!(matches!(ended, OneSeat::NotDispatched(_)), "{said}");
            assert_eq!(*asked.borrow(), vec![pane.clone(); passes + 1], "{said}");
            assert_eq!(said.contains(words), passes == 1, "{said}");
            assert!(!judged, "no command follows a refused request");
            let shown = rig.must(&["capture-pane", "-p", "-t", &pane]);
            assert_eq!(shown.trim(), "", "nothing was typed");
            let journal = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
            assert!(!journal.contains("\"action\":\"ask\""), "{journal}");
        }
    }

    #[test]
    fn only_a_complete_bound_reply_is_fact_a() {
        let hit = reply(ID, "main", true);
        let caller = reply_fact(&hit, ID, b"main", b"s").expect("the bound reply");
        assert_eq!(caller.server, "/sock");
        assert_eq!(caller.pane, "%1");
        assert_eq!(caller.session_uuid, UUID);
        assert!(reply_fact(&reply(ID, "main", false), ID, b"main", b"s").is_none());
        assert!(reply_fact(&hit, "ae-20260917T120000Z-00000000", b"main", b"s").is_none());
        assert!(reply_fact(&hit, ID, b"worker.0", b"s").is_none());
    }

    #[test]
    fn only_a_bound_row_plus_event_is_fact_b() {
        let row = format!("ts\t{TO}\tgoal\t{ID} keep\n").into_bytes();
        let summary = format!("{ID} keep");
        let event = ev(
            &[("action", "memo"), ("actor", TO), ("summary", &summary)],
            true,
        );
        let events = [event.clone(), event].concat();
        assert!(memo_fact(&events, &row, 0, 0, ID.as_bytes(), TO.as_bytes()).is_some());
        assert!(memo_fact(&events, &row, events.len(), 0, ID.as_bytes(), TO.as_bytes()).is_none());
        assert!(memo_fact(&events, &row, 0, row.len(), ID.as_bytes(), TO.as_bytes()).is_none());
        let untokened = format!("ts\t{TO}\tgoal\tno token here\n").into_bytes();
        assert!(memo_fact(&events, &untokened, 0, 0, ID.as_bytes(), TO.as_bytes()).is_none());
        let silent = ev(
            &[("action", "memo"), ("actor", TO), ("summary", &summary)],
            false,
        );
        assert!(memo_fact(&silent, &row, 0, 0, ID.as_bytes(), TO.as_bytes()).is_none());
        assert!(memo_fact(&events, b"", 0, 0, ID.as_bytes(), TO.as_bytes()).is_none());
    }

    fn carried() -> Carried {
        let triple = tracked::IdentityTriple {
            server: "/sock".to_owned(),
            pane: "%1".to_owned(),
            session_uuid: UUID.to_owned(),
        };
        Carried {
            slot: "main".to_owned(),
            session: "s".to_owned(),
            uuid: UUID.to_owned(),
            reply: triple.clone(),
            memo: triple,
        }
    }

    fn viewer(slot: &str, uuid: OptionReading) -> ObservedViewer {
        ObservedViewer {
            slot: Some(slot.to_owned()),
            session: Some("s".to_owned()),
            agent: Some(TO.to_owned()),
            session_uuid: uuid,
            socket_path: Some("/sock".to_owned()),
        }
    }

    #[test]
    fn the_reproof_names_its_leg() {
        let held = carried();
        let live = viewer("main", OptionReading::Set(UUID.to_owned()));
        assert!(judge_viewer(&live, "%1", &held).is_ok());
        let restamped = viewer("worker.0", OptionReading::Set(UUID.to_owned()));
        assert_eq!(
            judge_viewer(&restamped, "%1", &held),
            Err(deliver::Leg::Live)
        );
        let other = viewer(
            "main",
            OptionReading::Set("22222222-2222-2222-2222-222222222222".to_owned()),
        );
        assert_eq!(
            judge_viewer(&other, "%1", &held),
            Err(deliver::Leg::Mismatch)
        );
    }

    /// A scratch session directory, removed on drop.
    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ae-seatcompact-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// (a) — every text `run_seat` hands to `deliver_guarded` leads with the
    /// spec's own `/`-led command (the provenance rule's ONE exception).
    #[test]
    fn every_dispatch_paste_leads_with_its_seats_command() {
        for spec in [
            crate::tool::CompactSpec::Guided {
                command: "/compact",
            },
            crate::tool::CompactSpec::Bare {
                command: "/compact",
            },
        ] {
            let mode = match spec {
                crate::tool::CompactSpec::Guided { .. } => Mode::Guided,
                _ => Mode::Bare,
            };
            let text = dispatch_text(mode, spec, ID);
            assert!(text.starts_with("/compact"), "{text}");
            assert!(text.starts_with('/'), "the slash leads: {text}");
        }
        // And the REAL adapter rows: every drivable command is `/`-led.
        for kind in [
            ToolKind::Claude,
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
        ] {
            if let crate::tool::CompactSpec::Guided { command }
            | crate::tool::CompactSpec::Bare { command } = kind.adapter().compact
            {
                assert!(command.starts_with('/'), "{kind:?}: {command}");
            }
        }
    }

    /// This core is not installed, so both texts name its full path: the shell of the seat can find
    /// another ae first. The text of an installed ae is pinned beside `CompactSpec`.
    #[test]
    fn both_texts_of_a_compaction_name_the_core_that_reads_the_brief() {
        let core = crate::shape::resolved_exe().expect("the test binary has a path");
        let core = crate::words::shell_word(&core.display().to_string());
        let spec = ToolKind::Claude.adapter().compact;
        let id = "ae-20260923T190939Z-0a5d2b92";
        let text = dispatch_text(Mode::Guided, spec, id);
        assert_eq!(
            text,
            format!("/compact checkpoint {id} saved; compact now, then re-read `{core} brief`")
        );
        assert!(spec.is_guided_dispatch(&text), "the board knows it: {text}");

        let prepared = crate::sanitize::prepare_body(b"", b"", "lead", &[]).expect("utf-8");
        let triple = tracked::IdentityTriple {
            server: "/sock".to_owned(),
            pane: "%1".to_owned(),
            session_uuid: UUID.to_owned(),
        };
        let body = compose_body(ID, &prepared, 7, &triple, Path::new("/state/sessions/sess"));
        let step = body.lines().find(|line| line.starts_with("3. "));
        let wanted = format!("3. After compaction, re-read `{core} brief` (never `memo read`).");
        assert_eq!(step, Some(wanted.as_str()));
    }

    /// (c) — R4's select: the verb cancels ONLY its own `ae:seats:` pending
    /// checkpoint. A foreign opener's stays pending, and the cancel carries the
    /// exact summary and the opener's own actor bytes.
    #[test]
    fn only_the_verbs_own_pending_checkpoint_is_cancelled() {
        let scratch = Scratch::new("cancel-own");
        let dir = scratch.0.as_path();
        let lines = [
            r#"{"ts":"t1","actor":"ae:seats:u1","action":"ask","target":"cl:lead","ref":"ae-1","actor_session":"sess","target_slot":"main","target_session":"sess","summary":"checkpoint"}"#,
            r#"{"ts":"t1","actor":"ext:human","action":"ask","target":"cl:lead","ref":"ae-2","actor_session":"sess","target_slot":"main","target_session":"sess","summary":"foreign"}"#,
            r#"{"ts":"t1","actor":"ae:seats:u2","action":"ask","target":"cl:lead","ref":"ae-3","actor_session":"sess","target_slot":"main","target_session":"sess","summary":"another run"}"#,
        ];
        std::fs::write(dir.join("events.jsonl"), format!("{}\n", lines.join("\n"))).expect("plant");
        let storage = store::open(dir);
        cancel_own_pending(
            &storage,
            "ae:seats:u1",
            "main",
            crate::events::SessionKey::named("sess"),
        )
        .expect("the cancel append");
        let rows = crate::requests::states(&storage.container());
        let row = |id: &[u8]| rows.iter().find(|row| row.id == id);
        assert_eq!(
            row(b"ae-1").map(|row| row.status),
            Some(crate::requests::Status::Cancelled)
        );
        assert_eq!(
            row(b"ae-1").map(|row| row.summary.as_slice()),
            Some(b"withdrawn: superseded by a fresh seat-compact checkpoint".as_slice())
        );
        assert_eq!(
            row(b"ae-2").map(|row| row.status),
            Some(crate::requests::Status::Pending),
            "a foreign opener is left alone"
        );
        assert_eq!(
            row(b"ae-3").map(|row| row.status),
            Some(crate::requests::Status::Pending),
            "another ae:seats: run is another opener"
        );
        let text = String::from_utf8_lossy(&storage.container()).into_owned();
        let cancel = text
            .lines()
            .find(|line| line.contains("\"action\":\"cancel\""))
            .expect("a cancel record");
        assert!(cancel.contains("\"actor\":\"ae:seats:u1\""), "{cancel}");
    }

    /// (d) — R2's timeout shape: a checkpoint that never closes past the bound
    /// skips as `checkpoint timeout`, records and pastes nothing, and is left
    /// open for the next mint's R4 cancel.
    #[test]
    fn a_checkpoint_that_never_closes_times_out_open() {
        let scratch = Scratch::new("timeout");
        let dir = scratch.0.as_path();
        let planted = format!(
            "{{\"ts\":\"t1\",\"actor\":\"ae:seats:u1\",\"action\":\"ask\",\"target\":\"{TO}\",\"ref\":\"{ID}\",\"actor_session\":\"s\",\"target_slot\":\"main\",\"target_session\":\"s\",\"summary\":\"checkpoint\"}}\n"
        );
        std::fs::write(dir.join("events.jsonl"), &planted).expect("plant");
        let storage = store::open(dir);
        let facts = wait_for_facts(
            dir,
            ID,
            b"main",
            b"s",
            TO.as_bytes(),
            storage.container().len(),
            0,
            Instant::now(),
        );
        assert!(facts.is_none(), "no reply and no memo: nothing dispatches");
        assert_eq!(
            String::from_utf8_lossy(&storage.container())
                .lines()
                .count(),
            1,
            "the wait pasted nothing and recorded nothing"
        );
        assert_eq!(
            crate::requests::states(&storage.container())
                .iter()
                .find(|row| row.id == ID.as_bytes())
                .map(|row| row.status),
            Some(crate::requests::Status::Pending),
            "the request stays open"
        );
        let outcome = Outcome::skipped(CHECKPOINT_TIMEOUT);
        assert_eq!(outcome.word(), "skipped (checkpoint timeout)");
        assert_eq!(outcome.reason(), Some("checkpoint timeout"));
    }

    /// (e) — the checkpoint BODY: the ref leads, then the baseline and target
    /// lines, then `(none)` and the R15 markers for a budgeted-out goal, an
    /// invalid ref and the over-cap ids.
    #[test]
    fn the_checkpoint_body_leads_with_the_ref_its_baseline_and_its_target() {
        use crate::sanitize::{self, Field, LedgerRef};
        let ids: Vec<String> = (0..=sanitize::MAX_REQUEST_IDS)
            .map(|n| format!("ae-20260917T090000Z-{n:08x}"))
            .collect();
        let mut refs: Vec<LedgerRef<'_>> = ids
            .iter()
            .enumerate()
            .map(|(position, id)| LedgerRef {
                position,
                bytes: id.as_bytes(),
            })
            .collect();
        refs.push(LedgerRef {
            position: 99,
            bytes: b"bogus",
        });
        let goal = "g".repeat(Field::Goal.budget() + 1);
        let prepared = sanitize::prepare_body(goal.as_bytes(), b"", "lead", &refs).expect("utf-8");
        let triple = tracked::IdentityTriple {
            server: "/sock".to_owned(),
            pane: "%1".to_owned(),
            session_uuid: UUID.to_owned(),
        };
        let body = compose_body(ID, &prepared, 7, &triple, Path::new("/state/sessions/sess"));
        let first = body.lines().next().expect("a first line");
        assert!(
            first.starts_with(&format!("SEATS CHECKPOINT {ID}")),
            "{first}"
        );
        assert!(body.contains("AE-SEATS-MEMO-BASELINE=7"), "{body}");
        assert!(
            body.contains(&format!("AE-SEATS-TARGET=/sock|%1|{UUID}")),
            "{body}"
        );
        assert!(
            body.contains(&format!("Goal:\n{}", sanitize::omit_marker(Field::Goal, 1))),
            "{body}"
        );
        assert!(
            body.contains("Latest decision checkpoint:\n(none)"),
            "{body}"
        );
        assert!(body.contains(&format!("\n{}\n", ids[16])), "{body}");
        assert!(
            !body.contains(&format!("\n{}\n", ids[0])),
            "the oldest id is over the cap: {body}"
        );
        assert!(
            body.contains(&format!("\n{}\n", sanitize::invalid_marker(1))),
            "{body}"
        );
        assert!(
            body.contains(&format!("\n{}\n", sanitize::over_cap_marker(1))),
            "{body}"
        );
    }

    #[test]
    fn the_runner_tells_an_unreadable_meta_from_damaged_rows() {
        let scratch = Scratch::new("incarnation");
        let meta = store::open(scratch.0.as_path()).meta_path();
        let rows = "session_id=S\nseat.main=a\n";
        std::fs::write(&meta, rows).expect("plant");
        let usable = seatcompact::incarnation(rows.as_bytes(), "main").ok_or(RowGap::Unusable);
        assert_eq!(incarnation(scratch.0.as_path(), "main"), usable);
        std::fs::write(&meta, "seat.main=a\n").expect("plant");
        let damaged = incarnation(scratch.0.as_path(), "main");
        assert_eq!(damaged, Err(RowGap::Unusable), "no session id");
        std::fs::remove_file(&meta).expect("unplant");
        let gone = incarnation(scratch.0.as_path(), "main");
        assert_eq!(gone, Err(RowGap::Unreadable), "no meta");
    }

    #[test]
    fn the_second_proof_refuses_proven_drift_and_passes_a_guard_it_never_had() {
        use RowGap::{Unreadable as Unread, Unusable};
        use deliver::Leg::{Live, Mismatch, Unreadable, Vacant};
        let row = |value: &str| Ok(vec![Some(value.as_bytes().to_vec())]);
        let held = row("S");
        for (viewer, rows, now, stamp, want) in [
            (Ok(()), &held, row("S"), Some(true), Ok(true)),
            (Err(Vacant), &held, row("S"), Some(true), Err(Vacant)),
            (
                Err(Unreadable),
                &held,
                row("S"),
                Some(true),
                Err(Unreadable),
            ),
            (Err(Live), &held, row("S"), Some(true), Err(Live)),
            (Ok(()), &held, row("T"), Some(true), Err(Mismatch)),
            (Ok(()), &held, Err(Unusable), Some(true), Err(Mismatch)),
            (Ok(()), &held, Err(Unread), Some(true), Ok(false)),
            (Ok(()), &held, row("S"), Some(false), Err(Mismatch)),
            (Ok(()), &held, row("S"), None, Ok(true)),
            (Ok(()), &Err(Unusable), row("T"), None, Ok(true)),
            (Ok(()), &Err(Unread), row("T"), Some(true), Ok(true)),
        ] {
            let got = post_proof(viewer, rows, now, stamp);
            assert_eq!(got, want, "{rows:?} {stamp:?}");
        }
    }

    #[test]
    fn a_sample_that_finishes_at_or_past_the_ceiling_is_never_accepted() {
        let start = Instant::now();
        let frame = |row: &str| FrameReading {
            state: HarnessState::Idle,
            current: Some(row.to_owned()),
        };
        // Clock readings in order: after wait 1, sample 1, wait 2, sample 2.
        let run = |clock: [u64; 4]| {
            let mut ticks = clock.into_iter();
            let mut sampled = 0;
            let end = watch_until(
                Watch::new(Some(frame("old"))).expect("a baseline"),
                start + Duration::from_secs(10),
                || start + Duration::from_secs(ticks.next().unwrap_or(99)),
                || {},
                || {
                    sampled += 1;
                    Sample::Frame(Some(frame("new")))
                },
                None,
            );
            (end, sampled)
        };
        let timeout = Observation::unobserved(seatcompact::TIMEOUT);
        assert_eq!(run([1, 2, 3, 4]), (Observation::Idle, 2), "inside");
        assert_eq!(
            run([1, 2, 3, 10]),
            (timeout.clone(), 2),
            "second idle at the ceiling"
        );
        assert_eq!(
            run([1, 2, 10, 11]),
            (timeout, 1),
            "a wait at the ceiling samples nothing"
        );
    }

    /// Fn doc + R1: the seat's open refs are the pending requests sent TO it
    /// or BY it, judged by its session's stable id (so across a rename), in
    /// ledger order.
    #[test]
    fn open_refs_take_requests_to_or_by_the_seat_across_a_rename() {
        let ask = |reference: &str, from: [&str; 2], to: [&str; 2]| {
            let ids = format!(r#""actor_session_id":"{UUID}","target_session_id":"{UUID}""#);
            format!(
                r#"{{"ts":"2026-10-10T12:00:00Z","actor":"x","action":"ask","target":"y","ref":"{reference}","actor_slot":"{}","actor_session":"{}","target_slot":"{}","target_session":"{}",{ids},"summary":"q"}}"#,
                from[0], from[1], to[0], to[1]
            )
        };
        let lines = [
            ask("ae-to", ["worker.0", "s"], ["main", "s"]),
            ask("ae-other", ["worker.0", "s"], ["worker.1", "s"]),
            ask("ae-by", ["main", "old"], ["worker.0", "old"]),
        ];
        let states = crate::requests::states(format!("{}\n", lines.join("\n")).as_bytes());
        let refs = open_refs(&states, "main", crate::events::SessionKey::new("s", UUID));
        let ids: Vec<&[u8]> = refs.iter().map(|found| found.bytes).collect();
        assert_eq!(ids, [b"ae-to".as_slice(), b"ae-by".as_slice()]);
    }

    fn clock_row(state: HarnessState, text: &str) -> FrameReading {
        FrameReading {
            state,
            current: Some(text.to_owned()),
        }
    }

    /// The first look is at 2 s. Each wait adds two seconds, even after
    /// evidence arrived. Count the waits too: a late check must not sleep again.
    fn run_clock(
        at: Option<u64>,
        cost: u64,
        mut draw: impl FnMut(u64) -> Sample,
    ) -> (Observation, u64, u64) {
        let start = Instant::now();
        let clock = Cell::new(0);
        let mut asks = 0_u64;
        let mut waits = 0_u64;
        let mut probe = || {
            asks += 1;
            let tick = clock.get();
            clock.set(tick + cost);
            at.is_some_and(|when| tick >= when)
        };
        let observed = watch_until(
            Watch::new(Some(clock_row(HarnessState::Idle, "before"))).expect("baseline"),
            start + Duration::from_mins(10),
            || start + Duration::from_secs(clock.get()),
            || {
                waits += 1;
                clock.set(clock.get() + 2);
            },
            || draw(clock.get()),
            at.map(|_| &mut probe as &mut dyn FnMut() -> bool),
        );
        assert_eq!(clock.get(), waits * 2 + cost * asks);
        (observed, clock.get(), asks)
    }

    #[test]
    fn only_a_refresh_with_a_new_record_spends_at_most_two_more_minutes_looking() {
        let timeout = Observation::unobserved(seatcompact::TIMEOUT);
        for pending in [
            Sample::Frame(Some(clock_row(HarnessState::Idle, "before"))),
            Sample::Frame(Some(clock_row(HarnessState::Busy, "after"))),
            Sample::Frame(None),
            Sample::Blind,
        ] {
            assert_eq!(
                run_clock(Some(6), 0, |_| pending.clone()),
                (timeout.clone(), 126, 3),
                "{pending:?}"
            );
        }
        assert_eq!(
            run_clock(Some(598), 0, |_| Sample::Blind),
            (timeout.clone(), 600, 299)
        );
        assert_eq!(
            run_clock(Some(602), 0, |_| Sample::Blind),
            (timeout.clone(), 600, 299)
        );
        assert_eq!(run_clock(None, 0, |_| Sample::Blind), (timeout, 600, 0));
    }

    #[test]
    fn the_clock_is_checked_after_the_probe_before_another_wait() {
        for cost in [598, 601] {
            assert_eq!(
                run_clock(Some(2), cost, |_| Sample::Blind),
                (Observation::unobserved(seatcompact::TIMEOUT), cost + 2, 1)
            );
        }
    }

    #[test]
    fn a_record_never_supplies_a_frame_or_overrules_a_guard() {
        let idle = || Sample::Frame(Some(clock_row(HarnessState::Idle, "new")));
        let result = run_clock(
            Some(2),
            0,
            |tick| if tick == 4 { Sample::Blind } else { idle() },
        );
        assert_eq!(result, (Observation::Idle, 8, 1));
        for stop in [
            seatcompact::RELAUNCHED,
            seatcompact::GUARD_UNAVAILABLE,
            "viewer mismatch",
        ] {
            let end = Observation::unobserved(stop);
            let result = run_clock(Some(2), 0, |tick| {
                if tick == 2 {
                    idle()
                } else {
                    Sample::Ended(end.clone())
                }
            });
            assert_eq!(result, (end, 4, 1));
        }
    }
}
