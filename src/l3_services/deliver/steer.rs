//! The busy steer: the owner's queued ask pasted into the RUNNING turn of the
//! orchestrator's codex 0.177.4 main seat with one Enter, proven by that
//! seat's own rollout ([`submit`]).
//!
//! One order ([`carry`]): the look, the marker, the release of the line's one
//! waiting copy, the load, the look again (inside the stage, directly before
//! the paste), the paste; then the pre-Enter look, the one Enter and the
//! receipt. Before the paste is invoked every failure puts the copy back,
//! withdraws the attempt and holds the line as busy; once it is invoked every
//! result keeps the marker live and pauses the line, so nothing is typed twice.
//!
//! Every look ([`seen`]) proves the same seat as the first one: its record and
//! its live start, read before the rollout; every pane fact is read after the
//! rollout, so a long read cannot hide a change of the pane.

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::payload::{self, Drawing, Shown};
use super::region::{self, Occupancy};
use super::{
    DeferHeld, Delivered, DeliveryVerification, Failure, NotStaged, PromptRead, Request, Stage,
    StageFailure, VoiceGate,
};
use crate::board::codex::{Receipt, TurnState};
use crate::board::{self, RolloutCursor, Since};
use crate::harness_state::{self, Staged};
use crate::inventory::{Roots, ServerId};
use crate::meta::{ProvenStart, RosterEntry, Rows, SteerStart};
use crate::tmux::{Key, ObservedClient, ObservedViewer, OptionReading, PaneSize, Styling};
use crate::tool::{InputModel, PasteChip, ToolKind};
use crate::tracked::{self, AddressGuard};
use crate::transport;

/// The codex release the steer is measured on; the seat's start pins it.
const RELEASE: &str = "0.177.4";
/// From this many framed scalars a line is too long to steer.
pub(crate) const MAX_SCALARS: usize = 1000;
/// How long the pre-Enter look waits for the paste to be drawn.
const SHOWN_WAIT: Duration = Duration::from_secs(5);
/// How long the receipt is read for after the Enter.
const RECEIPT_WAIT: Duration = Duration::from_secs(10);
/// How often the drawn paste and the receipt are read again.
const POLL: Duration = Duration::from_millis(50);
/// What codex 0.177.4 draws dim in an empty box, and only there (measured,
/// `codex-working-0.177.4-80x30`).
const PLACEHOLDER: &str = "Ask Codex to do anything";

/// The one waiting copy of a console line: retired before the paste, put back
/// when the attempt withdraws before it.
pub(crate) trait Custody {
    /// Retire the copy.
    fn release(&mut self) -> Result<(), String>;
    /// Put the copy back for the same id.
    fn restore(&mut self) -> Result<(), String>;
}

/// Where a steered line comes from: a console line with its one waiting copy,
/// or the web, whose claim holds no text to retire.
pub(crate) enum Origin<'c> {
    Console(&'c mut dyn Custody),
    Web,
}

/// What a steer carries beside its request: the digest its marker names,
/// where the line comes from, and what runs once the Enter is sent, before the
/// first receipt read (`false` stops the attempt there: the marker stays live).
pub(crate) struct Steering<'c> {
    pub(crate) digest: String,
    pub(crate) origin: Origin<'c>,
    pub(crate) receipt_wait: Option<&'c mut dyn FnMut() -> bool>,
}

/// Whether a line fits a steer ([`fit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    Steers,
    /// [`MAX_SCALARS`] or more framed scalars.
    TooLong,
    /// Plain and under [`MAX_SCALARS`], but more rows than this pane's box
    /// keeps whole, or no column for it: a larger pane would steer it.
    Pane,
    /// Not plain: a control character but LF, or a cell not one column wide.
    Holds,
}

/// Whether `framed` steers into a box whose text starts at `column` of a pane
/// `size`: fewer than [`MAX_SCALARS`] scalars, each one cell wide, no control
/// character but LF, and the rows it needs within half the pane less two.
pub(crate) fn fit(framed: &str, size: &PaneSize, column: usize) -> Fit {
    if framed.chars().count() >= MAX_SCALARS {
        return Fit::TooLong;
    }
    let plain = framed.chars().all(|ch| {
        ch == '\n' || (!ch.is_control() && crate::event_text::terminal_cell_width(ch) == 1)
    });
    if !plain {
        return Fit::Holds;
    }
    let edge = size.width.saturating_sub(column + 1);
    let room = (size.height / 2).saturating_sub(2);
    if edge > 0 && payload::rows_needed(framed, InputModel::StyleDelimited, edge) <= room {
        Fit::Steers
    } else {
        Fit::Pane
    }
}

/// What the stage did ([`Steps::stage`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pasting {
    /// Nothing was pasted, and why.
    Withheld(String),
    /// The paste is in the box.
    Pasted,
    /// The paste was invoked and its result is unknown.
    Unsure,
}

/// What the Enter does, as the pre-Enter look proved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landing {
    /// The turn still runs: the Enter joins it.
    Joins,
    /// The turn ended with the paste in the box: the Enter opens a new one.
    Opens,
}

/// How a carry ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Carried {
    /// Nothing was typed and the attempt is withdrawn: the line waits again.
    Held(String),
    /// The paste may have landed: the marker stays live, nothing is resent.
    Paused(String),
    /// The rollout holds the ask under the proved turn.
    Sent,
}

/// The steps [`carry`] orders, each one read or one effect.
trait Steps {
    fn look(&mut self) -> Result<(), String>;
    fn mark(&mut self) -> Result<(), String>;
    fn release(&mut self) -> Result<(), String>;
    fn stage(&mut self) -> Pasting;
    fn restore(&mut self) -> Result<(), String>;
    fn withdraw(&mut self) -> Result<(), String>;
    fn landing(&mut self) -> Result<Landing, String>;
    fn enter(&mut self) -> bool;
    /// Whether the attempt goes on to read its receipt once the Enter is sent.
    fn waited(&mut self) -> bool;
    fn receipt(&mut self, landing: Landing) -> Result<(), String>;
}

/// The carry's one order. A failure before the marker holds with nothing
/// written; one between the marker and the paste puts the copy back, then
/// withdraws the attempt, and pauses instead when either write fails; from the
/// paste on, every failure pauses.
fn carry(steps: &mut impl Steps) -> Carried {
    if let Err(why) = steps.look() {
        return Carried::Held(why);
    }
    if let Err(why) = steps.mark() {
        return Carried::Held(format!("the marker was not written ({why})"));
    }
    let why = match steps.release().map(|()| steps.stage()) {
        Ok(Pasting::Pasted) => return landed(steps),
        Ok(Pasting::Unsure) => return Carried::Paused("the paste reported a failure".into()),
        Ok(Pasting::Withheld(why)) | Err(why) => why,
    };
    match steps.restore().and_then(|()| steps.withdraw()) {
        Ok(()) => Carried::Held(why),
        Err(lost) => Carried::Paused(format!("{why}; not withdrawn ({lost})")),
    }
}

/// The carry after the paste: the pre-Enter look, one Enter, the receipt.
fn landed(steps: &mut impl Steps) -> Carried {
    let landing = match steps.landing() {
        Ok(landing) => landing,
        Err(why) => return Carried::Paused(why),
    };
    if !steps.enter() {
        return Carried::Paused("the Enter was not sent".into());
    }
    if !steps.waited() {
        return Carried::Paused("the attempt stopped before its receipt".into());
    }
    match steps.receipt(landing) {
        Ok(()) => Carried::Sent,
        Err(why) => Carried::Paused(why),
    }
}

/// Steer `request` after its read-only gates ([`super::deliver_with`]): only a
/// queued owner ask under its bound seat's guard, framed whole, carries.
pub(super) fn submit(
    request: &Request<'_>,
    guard: Option<&AddressGuard<'_>>,
    steering: Steering<'_>,
    body_file: &str,
    framed: &str,
    gate: VoiceGate,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    // The tracked run names the console's sender as it renders it
    // ([`tracked::display_sender`]), never as it stores it.
    let owner =
        request.actor == tracked::CONSOLE_DISPLAY && request.action == tracked::Kind::Ask.action();
    let Some(guard) = guard.filter(|guard| guard.queued() && owner) else {
        writeln!(
            err,
            "ae: {} to {} REFUSED — only a queued owner ask steers; nothing was pasted.",
            request.action, request.logged_target
        )?;
        return Ok(Err(super::refused(body_file, Stage::BeforeInput)));
    };
    let carried = carry(&mut Real {
        request,
        guard,
        steering,
        body_file,
        framed,
        gate,
        attempt: attempt(),
        seat: None,
        look: None,
        err: &mut *err,
    });
    let (action, target) = (request.action, request.logged_target);
    match carried {
        Carried::Sent => Ok(Ok(Delivered {
            body_file: body_file.to_owned(),
            framed: framed.to_owned(),
            verification: DeliveryVerification::Verified,
        })),
        Carried::Held(why) => {
            writeln!(
                err,
                "ae: {action} to {target} HELD — {why}; nothing was typed."
            )?;
            Ok(Err(Failure::Abandoned {
                held: DeferHeld::TurnRunning,
            }))
        }
        Carried::Paused(why) => {
            writeln!(
                err,
                "ae: {action} to {target} PAUSED — {why}; it may have landed in the running turn and is not resent. Body at {body_file}."
            )?;
            Ok(Err(Failure::Steered {
                body_file: body_file.to_owned(),
            }))
        }
    }
}

/// A fresh attempt nonce: 8 lowercase hex.
fn attempt() -> String {
    use std::hash::{BuildHasher as _, RandomState};
    let drawn = RandomState::new().hash_one(std::process::id());
    format!("{:08x}", drawn & 0xffff_ffff)
}

/// The seat as its meta records it for a steer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recorded {
    start: ProvenStart,
    entry: RosterEntry,
    session_id: String,
}

/// The steer proof `meta` records for `slot` under state root `root`: the
/// orchestrator seat's main codex slot, by the launch's own predicate
/// ([`crate::run::steer::applies_in`]); a whole codex 0.177.4 steer start of
/// the slot's current launch; the slot's codex entry with its bound
/// conversation; and the session id.
fn record_of(meta: &[u8], slot: &str, root: Option<&Path>) -> Result<Recorded, &'static str> {
    if !crate::run::steer::applies_in(meta, slot, ToolKind::steered(), root) {
        return Err("not the orchestrator seat's main codex slot");
    }
    let Rows::Valid(SteerStart { release, start }) = crate::meta::steer_start(meta, slot) else {
        return Err("no steer start is recorded");
    };
    let launch = crate::meta::sole_value(meta, &format!("launch_id.{slot}"));
    if release != RELEASE || launch != Some(start.launch_id.as_bytes()) {
        return Err("the recorded start is not this launch of codex 0.177.4");
    }
    let text = std::str::from_utf8(meta).map_err(|_| "the seat's record is not UTF-8")?;
    let parsed = crate::meta::Meta::parse(text);
    let entry = parsed
        .roster()
        .iter()
        .find(|entry| {
            entry.slot == slot
                && entry.harness_session.is_some()
                && entry
                    .binary
                    .as_deref()
                    .and_then(ToolKind::from_known_binary_name)
                    == Some(ToolKind::steered())
        })
        .cloned()
        .ok_or("no bound codex conversation is recorded")?;
    let session_id = parsed.session_id().ok_or("no session id is recorded")?;
    Ok(Recorded {
        start,
        entry,
        session_id: session_id.to_owned(),
    })
}

/// One look at the live seat's start: the pane's stamps, its pid, the one
/// `binary` process under it and that process's start identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Witness {
    viewer: ObservedViewer,
    pane_pid: u32,
    pid: u32,
    identity: String,
}

fn witness(server: &ServerId, pane: &str, binary: &str) -> Option<Witness> {
    let viewer = transport::observe_viewer(server, pane)?;
    let pane_pid = transport::observe_pane_probe(server, pane)?.pid?;
    let table = crate::procs::snapshot()?;
    let pid = crate::procs::outer_tool(&table, pane_pid, binary).ok()?;
    let identity = match transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)) {
        Some((true, printed)) => crate::procs::start_identity(&printed)?,
        _ => return None,
    };
    Some(Witness {
        viewer,
        pane_pid,
        pid,
        identity,
    })
}

/// The seat one look proved: its record and its live start. Every later look
/// of the same attempt must find both unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seat {
    recorded: Recorded,
    start: Witness,
}

/// A look's proven turn: the cursor the receipt starts at, the turn it found
/// open, and the seat both are read through.
#[derive(Debug, Clone)]
struct Look {
    cursor: RolloutCursor,
    turn: String,
    seat: Seat,
}

/// The reads one look makes of the live seat ([`seen`]), each one call:
/// [`Real`] reads tmux, ps and the meta.
trait Observe {
    /// Whether the address guard still proves the bound seat; a refusal is
    /// journaled as reaching `stage`.
    fn address(&mut self, stage: Stage) -> Result<bool, String>;
    /// The seat's steer record ([`record_of`]).
    fn record(&mut self) -> Result<Recorded, String>;
    /// The live start of the pane's `binary` process.
    fn start(&mut self, binary: &str) -> Option<Witness>;
    /// One styled capture of the pane.
    fn capture(&mut self) -> Option<String>;
    fn title(&mut self) -> Option<String>;
    /// Whether the pane is in a mode; `None` when that cannot be read.
    fn mode(&mut self) -> Option<bool>;
    fn size(&mut self) -> Option<PaneSize>;
    /// The youngest recent view of the pane ([`viewed`]) from the whole client
    /// census and the clock; an error when either cannot be read.
    fn attention(&mut self) -> Result<Option<i64>, String>;
    /// Whether `capture` shows a prompt or a dictation.
    fn prompted(&mut self, capture: &str) -> bool;
}

/// What one look is for.
struct At<'a> {
    /// How far the delivery got: where a refused address is journaled.
    stage: Stage,
    /// The seat an earlier look of this attempt proved; `None` for the first.
    bound: Option<&'a Seat>,
    slot: &'a str,
    session: &'a str,
}

/// The facts one look reads after its capture.
struct Facts {
    after: Option<Witness>,
    again: Option<Recorded>,
    title: Option<String>,
    mode: Option<bool>,
    attention: Result<Option<i64>, String>,
}

/// One look at the seat: the address, the record and the live start (the
/// seat `at` is bound to, when it is), then `read` on the record (the
/// rollout, which can take long), and only then the pane: ONE capture, its
/// title, mode, size and attention, `judge` on them, the start and the record
/// again ([`proven`]), and the prompt on that capture. Last, `fence` on the
/// record and `judge`'s answer checks that the rollout is still the generation
/// `read` assessed, so no pane fact outlives the rollout it was judged with.
/// Returns `judge`'s answer and the seat it was read on.
fn seen<R, T>(
    observe: &mut impl Observe,
    at: &At<'_>,
    read: impl FnOnce(&Recorded) -> Result<R, String>,
    judge: impl FnOnce(R, &str, &PaneSize) -> Result<T, String>,
    fence: impl FnOnce(&Recorded, &T) -> Result<(), String>,
) -> Result<(T, Seat), String> {
    if !observe.address(at.stage)? {
        return Err("the seat is no longer the one bound".to_owned());
    }
    let recorded = observe.record()?;
    let binary = recorded.entry.binary.clone().unwrap_or_default();
    let start = observe
        .start(&binary)
        .ok_or("the seat's start cannot be read")?;
    let seat = Seat { recorded, start };
    if at.bound.is_some_and(|bound| *bound != seat) {
        return Err("the seat is not the one the attempt's first look proved".to_owned());
    }
    let rolled = read(&seat.recorded)?;
    let capture = observe.capture().ok_or("the seat cannot be captured")?;
    let title = observe.title();
    let mode = observe.mode();
    let size = observe.size().ok_or("no pane size")?;
    let attention = observe.attention();
    let judged = judge(rolled, &capture, &size);
    let facts = Facts {
        after: observe.start(&binary),
        again: observe.record().ok(),
        title,
        mode,
        attention,
    };
    proven(&seat, at, &facts)?;
    if observe.prompted(&capture) {
        return Err("the seat shows a prompt or a dictation".to_owned());
    }
    let judged = judged?;
    fence(&seat.recorded, &judged)?;
    Ok((judged, seat))
}

/// The look before the paste ([`seen`]): `read` takes the rollout cursor
/// first, the box must be empty with the line fitting, and `fence` on that
/// cursor, after every pane check, must find the rollout the cursor assessed.
fn ready_look<C>(
    observe: &mut impl Observe,
    at: &At<'_>,
    framed: &str,
    read: impl FnOnce(&Recorded) -> Result<C, String>,
    fence: impl FnOnce(&C) -> Result<(), String>,
) -> Result<(C, Seat), String> {
    seen(
        observe,
        at,
        read,
        |cursor, capture, size| empty_box(capture, framed, size).map(|()| cursor),
        |_, cursor| fence(cursor),
    )
}

/// The look directly before the Enter ([`seen`]): `read` assesses where the
/// turn stands and which rollout generation it read, the box shows exactly
/// `framed` on the frame that agrees with it ([`landing_of`]), and `fence`,
/// after every pane check, must find that generation unchanged.
fn final_look<G: Copy>(
    observe: &mut impl Observe,
    at: &At<'_>,
    framed: &str,
    read: impl FnOnce(&Recorded) -> (Since, Option<G>),
    fence: impl FnOnce(Option<G>) -> Result<(), String>,
) -> Result<Landing, String> {
    let ((landing, _), _) = seen(
        observe,
        at,
        |recorded| Ok(read(recorded)),
        |(since, generation), capture, size| {
            landing_of(capture, framed, size, &since).map(|to| (to, generation))
        },
        |_, (_, generation)| fence(*generation),
    )?;
    Ok(landing)
}

/// The whole looks one step takes while the rollout grows under them.
const LOOKS: usize = 3;

/// `look` again, at most [`LOOKS`] times in all, while its fence finds only
/// that the rollout grew or was written after its read ([`board::CHANGED`]):
/// each try is a whole new look, and no fact of a refused one is kept.
fn fenced<T>(mut look: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut tries = 1;
    loop {
        match look() {
            Err(why) if why == board::CHANGED && tries < LOOKS => tries += 1,
            done => return done,
        }
    }
}

/// Whether one look's `facts` prove `seat` for a steer: its start unchanged
/// across the look and the one its record names, the pane stamped with the
/// slot and session, the bound conversation's title, no mode, and no person
/// known to look at it.
fn proven(seat: &Seat, at: &At<'_>, facts: &Facts) -> Result<(), String> {
    let (recorded, start) = (&seat.recorded, &seat.start);
    let started = facts.after.as_ref() == Some(start)
        && facts.again.as_ref() == Some(recorded)
        && start.pid == recorded.start.pid
        && start.identity == recorded.start.identity
        && start.viewer.slot.as_deref() == Some(at.slot)
        && start.viewer.session.as_deref() == Some(at.session)
        && start.viewer.session_uuid == OptionReading::Set(recorded.session_id.clone());
    if !started {
        return Err("the seat's start changed under the look".to_owned());
    }
    let titled = recorded
        .entry
        .harness_session
        .as_deref()
        .and_then(|thread| thread.get(..29))
        .is_some_and(|head| facts.title.as_deref() == Some(format!("{head}...").as_str()));
    if !titled {
        return Err("the pane's title is not the bound conversation's".to_owned());
    }
    if facts.mode != Some(false) {
        return Err("the pane is in a mode".to_owned());
    }
    match &facts.attention {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err("a person is looking at the pane".to_owned()),
        Err(why) => Err(format!("who looks at the pane is unknown ({why})")),
    }
}

/// The youngest view of `pane` inside [`super::VIEW_GRACE`] among `clients`
/// at epoch `now`, `None` for none. A client of the pane whose input time
/// cannot be read refuses: no view is ruled out unread.
fn viewed(clients: &[ObservedClient], pane: &str, now: i64) -> Result<Option<i64>, &'static str> {
    let mut youngest: Option<i64> = None;
    for client in clients.iter().filter(|client| client.pane == pane) {
        let epoch = client
            .activity
            .and_then(|epoch| i64::try_from(epoch).ok())
            .ok_or("a client's input time cannot be read")?;
        let age = now.saturating_sub(epoch).max(0);
        if age < super::VIEW_GRACE {
            youngest = Some(youngest.map_or(age, |seen| seen.min(age)));
        }
    }
    Ok(youngest)
}

/// Whether the composer read and the frame read take the same box: the live
/// prompt row (bold, not dim) is the last row that opens with `›`.
fn one_box(capture: &str) -> Result<(), String> {
    let live = region::live_prompt_line(capture, InputModel::StyleDelimited);
    match (live, harness_state::codex_prompt_line(capture)) {
        (Some(live), Some(ruled)) if live == ruled => Ok(()),
        _ => Err("the box and the frame are read on different rows".to_owned()),
    }
}

/// Whether `capture` shows codex's box empty under a running turn, read on one
/// box ([`one_box`]): the placeholder alone in it, the Working row over it,
/// and `framed` fitting it whole.
fn empty_box(capture: &str, framed: &str, size: &PaneSize) -> Result<(), String> {
    match box_fit(capture, framed, size)? {
        Fit::Steers => Ok(()),
        Fit::TooLong => Err("too long to steer".to_owned()),
        Fit::Pane | Fit::Holds => Err("the line does not fit the box whole".to_owned()),
    }
}

/// How `framed` fits the box `capture` shows empty under a running turn, read
/// on one box ([`one_box`]); an error when the box is not that.
fn box_fit(capture: &str, framed: &str, size: &PaneSize) -> Result<Fit, String> {
    one_box(capture)?;
    if region::occupancy(capture, InputModel::StyleDelimited) != Occupancy::Idle
        || !region::placeholder_only(capture, PLACEHOLDER)
    {
        return Err("the box is not empty".to_owned());
    }
    if !harness_state::codex_running_empty(capture) {
        return Err("no running turn is drawn".to_owned());
    }
    let (column, _) =
        region::box_rows(capture, InputModel::StyleDelimited).ok_or("the box cannot be read")?;
    Ok(fit(framed, size, column))
}

/// How codex 0.177.4 draws a pasted line in a box `columns` wide.
const fn drawing(columns: Option<usize>) -> Drawing {
    Drawing {
        model: InputModel::StyleDelimited,
        chip: PasteChip::None,
        columns,
    }
}

/// What the Enter does, by one capture and the rollout `since` the cursor:
/// the box shows exactly `framed`, read on the same box as the frame, and the
/// frame and the rollout agree on the turn.
fn landing_of(
    capture: &str,
    framed: &str,
    size: &PaneSize,
    since: &Since,
) -> Result<Landing, String> {
    one_box(capture)?;
    if payload::shown(capture, drawing(Some(size.width)), framed) != Some(Shown::Text) {
        return Err("the box does not show exactly the paste".to_owned());
    }
    match (harness_state::codex_staged(capture), since) {
        (Some(Staged::Working), Since::Open) => Ok(Landing::Joins),
        (Some(Staged::Idle), Since::Ended) => Ok(Landing::Opens),
        (_, Since::Doubt(why)) => Err((*why).to_owned()),
        _ => Err("the frame and the rollout disagree on the turn".to_owned()),
    }
}

/// The carry against the live seat.
struct Real<'r, 'a, 's, W: Write> {
    request: &'r Request<'a>,
    guard: &'r AddressGuard<'a>,
    steering: Steering<'s>,
    body_file: &'r str,
    framed: &'r str,
    gate: VoiceGate,
    attempt: String,
    /// The seat the attempt's first look proved.
    seat: Option<Seat>,
    /// The look directly before the paste: the receipt starts at its cursor.
    look: Option<Look>,
    err: &'r mut W,
}

impl<W: Write> Real<'_, '_, '_, W> {
    /// A look before the paste: an empty box under a running turn's Working
    /// row, the line's fit, and a fresh rollout cursor with that turn open, on
    /// the seat the first look proved.
    fn ready(&mut self) -> Result<Look, String> {
        let (framed, request) = (self.framed, self.request);
        let bound = self.seat.clone();
        let at = At {
            stage: Stage::BeforeInput,
            bound: bound.as_ref(),
            slot: request.pane_slot,
            session: request.target_session,
        };
        let home = crate::doors::home();
        let (cursor, seat) = fenced(|| {
            ready_look(
                &mut *self,
                &at,
                framed,
                |recorded| board::rollout_cursor(&recorded.entry, home.as_deref()),
                |cursor| board::unchanged(cursor, cursor.generation()).map_err(str::to_owned),
            )
        })?;
        let TurnState::Open(turn) = cursor.turn().clone() else {
            return Err("the rollout shows no running turn".to_owned());
        };
        Ok(Look { cursor, turn, seat })
    }

    /// Append one steer row of this attempt to the request's journal.
    fn append(&self, action: &str, summary: &str) -> Result<(), String> {
        let web = matches!(self.steering.origin, Origin::Web);
        let line =
            tracked::steer_line(action, self.request.reference, summary, self.body_file, web);
        crate::store::open(self.request.dir)
            .append_event(&line)
            .map_err(|why| why.to_string())
    }
}

impl<W: Write> Observe for Real<'_, '_, '_, W> {
    fn address(&mut self, stage: Stage) -> Result<bool, String> {
        self.guard
            .check_at(stage, &mut *self.err)
            .map_err(|why| why.to_string())
    }

    fn record(&mut self) -> Result<Recorded, String> {
        Pane(self.request).record()
    }

    fn start(&mut self, binary: &str) -> Option<Witness> {
        Pane(self.request).start(binary)
    }

    fn capture(&mut self) -> Option<String> {
        Pane(self.request).capture()
    }

    fn title(&mut self) -> Option<String> {
        Pane(self.request).title()
    }

    fn mode(&mut self) -> Option<bool> {
        Pane(self.request).mode()
    }

    fn size(&mut self) -> Option<PaneSize> {
        Pane(self.request).size()
    }

    fn attention(&mut self) -> Result<Option<i64>, String> {
        Pane(self.request).attention()
    }

    fn prompted(&mut self, capture: &str) -> bool {
        Pane(self.request).prompted(self.gate, capture)
    }
}

/// The live reads of `request`'s seat, shared by the carry and the
/// prediction before the claim.
struct Pane<'r, 'a>(&'r Request<'a>);

impl Pane<'_, '_> {
    fn record(&self) -> Result<Recorded, String> {
        let dir = super::target_meta_dir(self.0);
        let meta = crate::meta::read_bytes(&dir)
            .map_err(|_| "the seat's record is unreadable".to_owned())?;
        // The seat is proved against the root its record lives in, as
        // `render::seat_role_of` proves it: the root the caller found the
        // session under (the web listener's bound root), never the running
        // process's own. A record outside both layouts proves nothing.
        let root = Roots::home_of(&dir);
        record_of(&meta, self.0.pane_slot, root).map_err(str::to_owned)
    }

    fn start(&self, binary: &str) -> Option<Witness> {
        witness(self.0.server, self.0.pane, binary)
    }

    fn capture(&self) -> Option<String> {
        transport::capture_screen(self.0.server, self.0.pane, Styling::Escapes)
    }

    fn title(&self) -> Option<String> {
        transport::observe_pane_title(self.0.server, self.0.pane)
    }

    fn mode(&self) -> Option<bool> {
        transport::observe_pane_mode(self.0.server, self.0.pane)
    }

    fn size(&self) -> Option<PaneSize> {
        transport::observe_pane_size(self.0.server, self.0.pane)
    }

    fn attention(&self) -> Result<Option<i64>, String> {
        let clients = transport::observe_clients_whole(self.0.server)
            .ok_or("the clients cannot be read whole")?;
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| "the clock reads before 1970")?;
        let now = i64::try_from(now.as_secs()).map_err(|_| "the clock is out of range")?;
        viewed(&clients, self.0.pane, now).map_err(str::to_owned)
    }

    fn prompted(&self, gate: VoiceGate, capture: &str) -> bool {
        let (server, pane) = (self.0.server, self.0.pane);
        super::prompt_on(server, pane, Some(ToolKind::steered()), Some(capture))
            != PromptRead::NoKnownPrompt
            || gate.held_by(Some(capture)).is_some()
    }
}

/// The look before any claim: no address guard exists yet, and the queue
/// proved the bound seat before it asked.
struct Ahead<'r, 'a> {
    pane: Pane<'r, 'a>,
    gate: VoiceGate,
}

impl Observe for Ahead<'_, '_> {
    fn address(&mut self, _: Stage) -> Result<bool, String> {
        Ok(true)
    }

    fn record(&mut self) -> Result<Recorded, String> {
        self.pane.record()
    }

    fn start(&mut self, binary: &str) -> Option<Witness> {
        self.pane.start(binary)
    }

    fn capture(&mut self) -> Option<String> {
        self.pane.capture()
    }

    fn title(&mut self) -> Option<String> {
        self.pane.title()
    }

    fn mode(&mut self) -> Option<bool> {
        self.pane.mode()
    }

    fn size(&mut self) -> Option<PaneSize> {
        self.pane.size()
    }

    fn attention(&mut self) -> Result<Option<i64>, String> {
        self.pane.attention()
    }

    fn prompted(&mut self, capture: &str) -> bool {
        self.pane.prompted(self.gate, capture)
    }
}

/// What a steer of `framed` to `request`'s seat would do now, from one look
/// before any claim, store or lock ([`seen`], fenced as the carry's are): the
/// line's [`Fit`] when the seat is the orchestrator's busy codex main seat,
/// proved as the carry proves it, with its box empty under a running turn the
/// rollout shows open; `None` when it is not. The carry proves all of it again.
pub(crate) fn predict(request: &Request<'_>, framed: &str) -> Option<Fit> {
    let tool = Some(ToolKind::steered());
    let gate = VoiceGate::of(&super::target_meta_dir(request), request.pane_slot, tool);
    let mut ahead = Ahead {
        pane: Pane(request),
        gate,
    };
    let at = At {
        stage: Stage::BeforeInput,
        bound: None,
        slot: request.pane_slot,
        session: request.target_session,
    };
    let home = crate::doors::home();
    let ((cursor, fits), _) = fenced(|| {
        seen(
            &mut ahead,
            &at,
            |recorded| board::rollout_cursor(&recorded.entry, home.as_deref()),
            |cursor, capture, size| box_fit(capture, framed, size).map(|fits| (cursor, fits)),
            |_, (cursor, _)| board::unchanged(cursor, cursor.generation()).map_err(str::to_owned),
        )
    })
    .ok()?;
    matches!(cursor.turn(), TurnState::Open(_)).then_some(fits)
}

impl<W: Write> Steps for Real<'_, '_, '_, W> {
    fn look(&mut self) -> Result<(), String> {
        let look = self.ready()?;
        self.seat = Some(look.seat);
        Ok(())
    }

    fn mark(&mut self) -> Result<(), String> {
        let summary = format!("steer {} {}", self.attempt, self.steering.digest);
        self.append(tracked::STEER_INPUT_ACTION, &summary)
    }

    fn release(&mut self) -> Result<(), String> {
        match &mut self.steering.origin {
            Origin::Console(copy) => copy.release(),
            Origin::Web => Ok(()),
        }
    }

    fn stage(&mut self) -> Pasting {
        let (server, pane, framed, gate) = (
            self.request.server,
            self.request.pane,
            self.framed,
            self.gate,
        );
        let buffer = super::buffer_name(pane);
        let mut look = None;
        let staged = super::stage_into_empty(
            server,
            (&buffer, framed.as_bytes()),
            pane,
            (gate, InputModel::StyleDelimited, None),
            || match self.ready() {
                Ok(found) => {
                    look = Some(found);
                    None
                }
                Err(why) => Some(why),
            },
        );
        self.look = look;
        match staged {
            Ok(()) => Pasting::Pasted,
            Err(NotStaged::Failure(StageFailure::Paste)) => Pasting::Unsure,
            Err(NotStaged::Failure(failure)) => Pasting::Withheld(format!("{failure:?}")),
            Err(NotStaged::Gone(why)) => Pasting::Withheld(why),
        }
    }

    fn restore(&mut self) -> Result<(), String> {
        match &mut self.steering.origin {
            Origin::Console(copy) => copy.restore(),
            Origin::Web => Ok(()),
        }
    }

    fn withdraw(&mut self) -> Result<(), String> {
        let summary = format!("steer {}", self.attempt);
        self.append(tracked::STEER_WITHDRAWN_ACTION, &summary)
    }

    fn landing(&mut self) -> Result<Landing, String> {
        let look = self.look.clone().ok_or("the paste has no proven look")?;
        let (framed, request) = (self.framed, self.request);
        let until = Instant::now() + SHOWN_WAIT;
        loop {
            let columns = self.size().map(|size| size.width);
            let drawn = self
                .capture()
                .and_then(|capture| payload::shown(&capture, drawing(columns), framed));
            if drawn == Some(Shown::Text) {
                break;
            }
            if Instant::now() >= until {
                return Err("the paste was not drawn".to_owned());
            }
            std::thread::sleep(POLL);
        }
        let at = At {
            stage: Stage::Pasted,
            bound: Some(&look.seat),
            slot: request.pane_slot,
            session: request.target_session,
        };
        let home = crate::doors::home();
        fenced(|| {
            final_look(
                &mut *self,
                &at,
                framed,
                |recorded| board::assess_since(&look.cursor, &recorded.entry, home.as_deref()),
                |generation| board::unchanged(&look.cursor, generation).map_err(str::to_owned),
            )
        })
    }

    fn enter(&mut self) -> bool {
        transport::send_key(self.request.server, self.request.pane, Key::Enter)
    }

    fn waited(&mut self) -> bool {
        self.steering
            .receipt_wait
            .as_mut()
            .is_none_or(|wait| wait())
    }

    fn receipt(&mut self, landing: Landing) -> Result<(), String> {
        let look = self.look.as_ref().ok_or("the paste has no proven look")?;
        let home = crate::doors::home();
        let until = Instant::now() + RECEIPT_WAIT;
        loop {
            let receipt = board::rollout_receipt(
                &look.cursor,
                &look.seat.recorded.entry,
                home.as_deref(),
                self.framed,
                self.request.reference,
            );
            match receipt {
                Receipt::Exact { turn_id, .. } => {
                    let joined = turn_id == look.turn;
                    return if joined == (landing == Landing::Joins) {
                        Ok(())
                    } else {
                        Err("the rollout filed the ask under another turn".to_owned())
                    };
                }
                Receipt::Doubt(why) => return Err(why.to_owned()),
                Receipt::Absent | Receipt::Torn if Instant::now() < until => {
                    std::thread::sleep(POLL);
                }
                Receipt::Absent | Receipt::Torn => {
                    return Err("no receipt in the rollout within 10 s".to_owned());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;

    use super::{
        At, Carried, Fit, Landing, MAX_SCALARS, Observe, Pasting, Recorded, Seat, Since, Stage,
        Steps, Witness, carry, empty_box, fenced, final_look, fit, one_box, ready_look, record_of,
        seen, viewed,
    };
    use crate::tmux::{ObservedClient, ObservedViewer, OptionReading, PaneSize};

    /// Steps that record their order and answer as told.
    #[derive(Default)]
    struct Script {
        done: Vec<&'static str>,
        fail: Vec<&'static str>,
        staged: Option<Pasting>,
        landing: Option<Landing>,
    }

    impl Script {
        fn step(&mut self, name: &'static str) -> Result<(), String> {
            self.done.push(name);
            if self.fail.contains(&name) {
                Err(format!("{name} failed"))
            } else {
                Ok(())
            }
        }
    }

    impl Steps for Script {
        fn look(&mut self) -> Result<(), String> {
            self.step("look")
        }
        fn mark(&mut self) -> Result<(), String> {
            self.step("mark")
        }
        fn release(&mut self) -> Result<(), String> {
            self.step("release")
        }
        fn stage(&mut self) -> Pasting {
            self.done.push("stage");
            self.staged.clone().unwrap_or(Pasting::Pasted)
        }
        fn restore(&mut self) -> Result<(), String> {
            self.step("restore")
        }
        fn withdraw(&mut self) -> Result<(), String> {
            self.step("withdraw")
        }
        fn landing(&mut self) -> Result<Landing, String> {
            self.step("landing")?;
            self.landing.ok_or_else(|| "unknown".to_owned())
        }
        fn enter(&mut self) -> bool {
            self.step("enter").is_ok()
        }
        fn waited(&mut self) -> bool {
            self.step("waited").is_ok()
        }
        fn receipt(&mut self, _: Landing) -> Result<(), String> {
            self.step("receipt")
        }
    }

    #[test]
    fn a_proved_steer_marks_before_it_releases_and_pastes_then_enters_once() {
        let mut script = Script {
            landing: Some(Landing::Joins),
            ..Script::default()
        };
        assert_eq!(carry(&mut script), Carried::Sent);
        let order = [
            "look", "mark", "release", "stage", "landing", "enter", "waited", "receipt",
        ];
        assert_eq!(script.done, order);
    }

    /// A stop between the Enter and the receipt (a listener cut there) pauses
    /// the line with its marker live and reads no receipt.
    #[test]
    fn a_stop_after_the_enter_pauses_before_any_receipt_read() {
        let mut script = Script {
            fail: vec!["waited"],
            landing: Some(Landing::Joins),
            ..Script::default()
        };
        assert!(matches!(carry(&mut script), Carried::Paused(_)));
        assert!(!script.done.contains(&"receipt"), "{:?}", script.done);
        assert!(!script.done.contains(&"withdraw"), "{:?}", script.done);
    }

    #[test]
    fn before_the_marker_nothing_is_written_and_the_line_holds() {
        for fail in ["look", "mark"] {
            let mut script = Script {
                fail: vec![fail],
                ..Script::default()
            };
            assert!(matches!(carry(&mut script), Carried::Held(_)), "{fail}");
            assert!(
                !script.done.contains(&"release"),
                "{fail}: {:?}",
                script.done
            );
            assert!(
                !script.done.contains(&"withdraw"),
                "{fail}: {:?}",
                script.done
            );
        }
    }

    #[test]
    fn a_failure_before_the_paste_restores_then_withdraws_and_holds() {
        let release = Script {
            fail: vec!["release"],
            ..Script::default()
        };
        let withheld = Script {
            staged: Some(Pasting::Withheld("box not empty".into())),
            ..Script::default()
        };
        for mut script in [release, withheld] {
            assert!(matches!(carry(&mut script), Carried::Held(_)));
            let tail = &script.done[script.done.len() - 2..];
            assert_eq!(tail, ["restore", "withdraw"], "{:?}", script.done);
            assert!(!script.done.contains(&"enter"));
        }
    }

    #[test]
    fn an_unwritten_withdrawal_or_restore_pauses_instead_of_holding() {
        for fail in ["restore", "withdraw"] {
            let mut script = Script {
                fail: vec![fail],
                staged: Some(Pasting::Withheld("late draft".into())),
                ..Script::default()
            };
            assert!(matches!(carry(&mut script), Carried::Paused(_)), "{fail}");
            assert!(!script.done.contains(&"enter"), "{fail}");
        }
    }

    #[test]
    fn once_the_paste_is_invoked_every_failure_pauses_with_at_most_one_enter() {
        let unsure = Script {
            staged: Some(Pasting::Unsure),
            ..Script::default()
        };
        let unknown = Script::default();
        let no_enter = Script {
            fail: vec!["enter"],
            landing: Some(Landing::Opens),
            ..Script::default()
        };
        let no_receipt = Script {
            fail: vec!["receipt"],
            landing: Some(Landing::Joins),
            ..Script::default()
        };
        for mut script in [unsure, unknown, no_enter, no_receipt] {
            assert!(matches!(carry(&mut script), Carried::Paused(_)));
            assert!(!script.done.contains(&"withdraw"), "{:?}", script.done);
            assert!(!script.done.contains(&"restore"), "{:?}", script.done);
            let enters = script.done.iter().filter(|step| **step == "enter").count();
            assert!(enters <= 1, "{:?}", script.done);
        }
    }

    #[test]
    fn the_fit_counts_scalars_cells_and_rows() {
        let size = |width, height| PaneSize {
            width,
            height,
            cursor_y: 0,
        };
        let long = "a".repeat(MAX_SCALARS - 1);
        assert_eq!(fit(&long, &size(720, 40), 2), Fit::Steers);
        assert_eq!(fit(&format!("{long}a"), &size(720, 40), 2), Fit::TooLong);
        let words = "word ".repeat(180);
        assert_eq!(fit(&words, &size(80, 20), 2), Fit::Pane, "measured clip");
        assert_eq!(
            fit(&words, &size(199, 39), 2),
            Fit::Steers,
            "the owner pane"
        );
        assert_eq!(fit("one", &size(3, 30), 2), Fit::Pane, "no column left");
        assert_eq!(fit("Check Grüße.", &size(80, 30), 2), Fit::Steers);
        for odd in ["tab\there", "wide 字", "bell \x07"] {
            assert_eq!(fit(odd, &size(80, 30), 2), Fit::Holds, "{odd:?}");
        }
    }

    const SESSION_ID: &str = "11111111-1111-4111-8111-111111111111";
    const THREAD: &str = "019b2e6c-1111-7222-8333-444455556666";
    const OTHER_THREAD: &str = "019b2e6c-9999-7222-8333-444455556666";
    /// The rows that make a session the orchestrator seat under `/state`.
    const SEAT: &str = "meta_agent=true\nlocal_config=/state/orchestrator.config\n";

    /// A codex seat's meta for `slot`, with a 0.177.4 steer start of its
    /// launch, and `rows` after it.
    fn meta(slot: &str, rows: &str) -> String {
        format!(
            "session_id={SESSION_ID}\nsession=fx\nseat.{slot}=lead\nagent_bin.{slot}=codex\n\
             launch_id.{slot}=tok-1\nharness_session.{slot}={THREAD}\n\
             steer_start.{slot}=0.177.4 {slot}:tok-1:4242:Mon15Dec0800002026\n{rows}"
        )
    }

    fn record(slot: &str, rows: &str) -> Result<Recorded, &'static str> {
        record_of(meta(slot, rows).as_bytes(), slot, Some(Path::new("/state")))
    }

    #[test]
    fn only_the_orchestrator_seats_main_codex_slot_has_a_steer_record() {
        let found = record("main", SEAT).expect("the seat's main slot");
        assert_eq!(found.entry.harness_session.as_deref(), Some(THREAD));
        assert_eq!(found.start.pid, 4242);
        assert_eq!(found.session_id, SESSION_ID);
        assert_eq!(
            record("main", "meta_agent=true\n"),
            Err("not the orchestrator seat's main codex slot"),
            "a forged steer start on a main with the role row alone"
        );
        assert_eq!(
            record("worker.0", SEAT),
            Err("not the orchestrator seat's main codex slot"),
            "a forged steer start on the orchestrator's worker"
        );
        let other_root = record_of(
            meta("main", SEAT).as_bytes(),
            "main",
            Some(Path::new("/other")),
        );
        assert!(other_root.is_err(), "another state root's overlay");
        let moved = meta("main", SEAT).replacen("0.177.4 main", "0.177.5 main", 1);
        assert!(record_of(moved.as_bytes(), "main", Some(Path::new("/state"))).is_err());
    }

    /// The title codex 0.177.4 sets for conversation `thread`.
    fn title_of(thread: &str) -> String {
        format!("{}...", &thread[..29])
    }

    /// A seat that answers every read from its fields and logs each read.
    struct Fake {
        log: Rc<RefCell<Vec<&'static str>>>,
        recorded: Recorded,
        start: Witness,
        title: String,
        /// The title once the rollout has been read, when it changes then.
        later_title: Option<String>,
        read: Rc<Cell<bool>>,
        attention: Result<Option<i64>, String>,
        stages: Vec<Stage>,
        /// What every capture shows.
        frame: &'static str,
    }

    impl Fake {
        fn new() -> Self {
            let viewer = ObservedViewer {
                slot: Some("main".to_owned()),
                session: Some("fx".to_owned()),
                session_uuid: OptionReading::Set(SESSION_ID.to_owned()),
                ..ObservedViewer::default()
            };
            Self {
                log: Rc::default(),
                recorded: record("main", SEAT).expect("the seat's main slot"),
                start: Witness {
                    viewer,
                    pane_pid: 100,
                    pid: 4242,
                    identity: "Mon15Dec0800002026".to_owned(),
                },
                title: title_of(THREAD),
                later_title: None,
                read: Rc::default(),
                attention: Ok(None),
                stages: Vec::new(),
                frame: "",
            }
        }

        fn note(&self, read: &'static str) {
            self.log.borrow_mut().push(read);
        }

        /// One look at `stage`, bound to `bound`; its rollout read logs
        /// `read` and changes nothing else.
        fn look(&mut self, stage: Stage, bound: Option<&Seat>) -> Result<Seat, String> {
            let at = At {
                stage,
                bound,
                slot: "main",
                session: "fx",
            };
            let (log, read) = (Rc::clone(&self.log), Rc::clone(&self.read));
            let rollout = |_: &Recorded| {
                log.borrow_mut().push("read");
                read.set(true);
                Ok(())
            };
            let fence = |_: &Recorded, (): &()| {
                log.borrow_mut().push("fence");
                Ok(())
            };
            seen(self, &at, rollout, |(), _, _| Ok(()), fence).map(|((), seat)| seat)
        }

        /// Where a first look at `stage` of the fixture seat stands.
        fn at(stage: Stage) -> At<'static> {
            At {
                stage,
                bound: None,
                slot: "main",
                session: "fx",
            }
        }
    }

    impl Observe for Fake {
        fn address(&mut self, stage: Stage) -> Result<bool, String> {
            self.note("address");
            self.stages.push(stage);
            Ok(true)
        }
        fn record(&mut self) -> Result<Recorded, String> {
            self.note("record");
            Ok(self.recorded.clone())
        }
        fn start(&mut self, _: &str) -> Option<Witness> {
            self.note("start");
            Some(self.start.clone())
        }
        fn capture(&mut self) -> Option<String> {
            self.note("capture");
            Some(self.frame.to_owned())
        }
        fn title(&mut self) -> Option<String> {
            self.note("title");
            let later = self.later_title.clone().filter(|_| self.read.get());
            Some(later.unwrap_or_else(|| self.title.clone()))
        }
        fn mode(&mut self) -> Option<bool> {
            self.note("mode");
            Some(false)
        }
        fn size(&mut self) -> Option<PaneSize> {
            self.note("size");
            Some(PaneSize {
                width: 80,
                height: 30,
                cursor_y: 0,
            })
        }
        fn attention(&mut self) -> Result<Option<i64>, String> {
            self.note("attention");
            self.attention.clone()
        }
        fn prompted(&mut self, _: &str) -> bool {
            self.note("prompted");
            false
        }
    }

    #[test]
    fn a_look_reads_the_rollout_before_every_pane_fact() {
        let mut fake = Fake::new();
        fake.look(Stage::BeforeInput, None)
            .expect("an unchanged seat");
        let order = [
            "address",
            "record",
            "start",
            "read",
            "capture",
            "title",
            "mode",
            "size",
            "attention",
            "start",
            "record",
            "prompted",
            "fence",
        ];
        assert_eq!(*fake.log.borrow(), order);
        assert_eq!(fake.stages, [Stage::BeforeInput]);
    }

    #[test]
    fn a_title_switched_during_the_rollout_read_holds_the_look() {
        let mut fake = Fake::new();
        fake.later_title = Some(title_of(OTHER_THREAD));
        let held = fake.look(Stage::BeforeInput, None);
        assert_eq!(
            held,
            Err("the pane's title is not the bound conversation's".to_owned())
        );
    }

    #[test]
    fn the_pre_enter_look_refuses_a_seat_rebound_after_the_paste() {
        let mut fake = Fake::new();
        let bound = fake
            .look(Stage::BeforeInput, None)
            .expect("the paste's look");
        assert_eq!(fake.look(Stage::Pasted, Some(&bound)), Ok(bound.clone()));
        assert_eq!(fake.stages.last(), Some(&Stage::Pasted));

        // The conversation rebound under the same seat token: a valid title of
        // the new conversation, the old rollout intact.
        let mut rebound = Fake::new();
        rebound.recorded.entry.harness_session = Some(OTHER_THREAD.to_owned());
        rebound.title = title_of(OTHER_THREAD);
        assert!(rebound.look(Stage::BeforeInput, None).is_ok(), "SETUP");
        let refused = rebound.look(Stage::Pasted, Some(&bound));
        assert_eq!(
            refused,
            Err("the seat is not the one the attempt's first look proved".to_owned())
        );
        assert_eq!(*rebound.log.borrow().last().expect("reads"), "start");

        let mut restarted = Fake::new();
        restarted.recorded.start.pid = 4343;
        restarted.start.pid = 4343;
        assert!(restarted.look(Stage::Pasted, Some(&bound)).is_err());
    }

    #[test]
    fn attention_is_read_whole_before_the_paste_and_before_the_enter() {
        for stage in [Stage::BeforeInput, Stage::Pasted] {
            let mut unread = Fake::new();
            unread.attention = Err("the clients cannot be read whole".to_owned());
            let refused = unread.look(stage, None).expect_err("unread attention");
            assert!(refused.contains("unknown"), "{stage:?}: {refused}");
            let mut looked = Fake::new();
            looked.attention = Ok(Some(1));
            assert!(looked.look(stage, None).is_err(), "{stage:?}");
        }
        let client = |pane: &str, activity| ObservedClient {
            name: "/dev/ttys001".to_owned(),
            session: "fx".to_owned(),
            pane: pane.to_owned(),
            activity,
        };
        assert_eq!(viewed(&[client("%1", Some(98))], "%1", 100), Ok(Some(2)));
        assert_eq!(viewed(&[client("%1", Some(90))], "%1", 100), Ok(None));
        assert_eq!(viewed(&[client("%1", Some(105))], "%1", 100), Ok(Some(0)));
        assert_eq!(viewed(&[client("%2", None)], "%1", 100), Ok(None));
        assert!(viewed(&[client("%1", None)], "%1", 100).is_err());
        assert!(viewed(&[client("%1", Some(u64::MAX))], "%1", 100).is_err());
    }

    /// The measured frame: codex 0.177.4 working over its empty box.
    const WORKING: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-working-0.177.4-80x30.esc");

    #[test]
    fn the_empty_box_is_the_placeholder_alone_on_the_live_prompt_row() {
        let size = PaneSize {
            width: 80,
            height: 30,
            cursor_y: 0,
        };
        assert_eq!(empty_box(WORKING, "steer this", &size), Ok(()));

        let blanks = WORKING.replacen("\x1b[2mAsk Codex to do anything\x1b[0m", "   ", 1);
        assert_ne!(blanks, WORKING, "SETUP: the placeholder is drawn dim");
        assert_eq!(
            super::region::occupancy(&blanks, crate::tool::InputModel::StyleDelimited),
            super::Occupancy::Idle,
            "SETUP: the composer read takes a draft of blanks for empty"
        );
        assert_eq!(
            empty_box(&blanks, "steer this", &size),
            Err("the box is not empty".to_owned())
        );

        // A transcript echo drawn live and the box's own prompt drawn dim: the
        // composer read and the frame read would take different rows.
        let split = WORKING.replacen("\x1b[1;2m› ", "\x1b[1m› ", 1).replacen(
            "\x1b[1m\x1b[39m›",
            "\x1b[1;2m\x1b[39m›",
            1,
        );
        let live = super::region::live_prompt_line(&split, crate::tool::InputModel::StyleDelimited);
        let ruled = crate::harness_state::codex_prompt_line(&split);
        assert!(
            live.is_some() && ruled.is_some() && live != ruled,
            "SETUP: {live:?} {ruled:?}"
        );
        assert_eq!(
            one_box(&split),
            Err("the box and the frame are read on different rows".to_owned())
        );
        assert_eq!(one_box(WORKING), Ok(()));
    }

    /// The measured frame: the framed owner ask pasted under a running turn.
    const DRAFTED: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-working-draft-framed-0.177.4-80x30.esc"
    );
    /// The ask pasted into [`DRAFTED`].
    const PAYLOAD: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-steer-payload-0.177.4.txt");

    /// Fence answers given out in order, one per look.
    type Fences = Rc<RefCell<Vec<Result<(), String>>>>;

    fn fences(answers: &[Result<(), &str>]) -> Fences {
        let answers = answers.iter().map(|answer| answer.map_err(str::to_owned));
        Rc::new(RefCell::new(answers.collect()))
    }

    /// The pre-Enter looks of one step on [`DRAFTED`] ([`fenced`] over
    /// [`final_look`]): each look's full read answers from `scans` at
    /// generation 7, and each fence from `answers`; every read logged in
    /// order.
    fn drafted_looks(
        scans: &[Since],
        answers: &Fences,
    ) -> (Result<Landing, String>, Vec<&'static str>) {
        let mut fake = Fake::new();
        fake.frame = DRAFTED;
        let log = Rc::clone(&fake.log);
        let scans = RefCell::new(scans.to_vec());
        let landing = fenced(|| {
            final_look(
                &mut fake,
                &Fake::at(Stage::Pasted),
                PAYLOAD,
                |_| {
                    log.borrow_mut().push("read");
                    (scans.borrow_mut().remove(0), Some(7_u8))
                },
                |generation| {
                    log.borrow_mut().push("fence");
                    assert_eq!(generation, Some(7), "the generation the read assessed");
                    answers.borrow_mut().remove(0)
                },
            )
        });
        let reads = log.borrow().clone();
        (landing, reads)
    }

    #[test]
    fn the_final_look_fences_the_assessed_generation_after_every_pane_check() {
        let (joined, reads) = drafted_looks(&[Since::Open], &fences(&[Ok(())]));
        assert_eq!(
            joined,
            Ok(Landing::Joins),
            "SETUP: the measured draft joins"
        );
        let first = |read: &str| reads.iter().position(|logged| *logged == read);
        assert!(first("read") < first("capture"), "{reads:?}");
        assert_eq!(first("prompted"), Some(reads.len() - 2), "{reads:?}");
        assert_eq!(reads.last(), Some(&"fence"), "{reads:?}");

        let replaced = "the rollout's path names another file";
        let (refused, reads) = drafted_looks(&[Since::Open], &fences(&[Err(replaced)]));
        assert_eq!(refused, Err(replaced.to_owned()));
        assert_eq!(reads.iter().filter(|read| **read == "fence").count(), 1);
    }

    #[test]
    fn a_grown_rollout_takes_a_whole_new_look_at_most_three_times() {
        let changed = Err(crate::board::CHANGED);
        let open = [Since::Open, Since::Open, Since::Open];
        let (landed, reads) = drafted_looks(&open, &fences(&[changed, changed, Ok(())]));
        assert_eq!(landed, Ok(Landing::Joins));
        assert_eq!(reads.iter().filter(|read| **read == "read").count(), 3);
        assert_eq!(reads.iter().filter(|read| **read == "capture").count(), 3);
        let (refused, reads) = drafted_looks(&open, &fences(&[changed, changed, changed, Ok(())]));
        assert_eq!(refused, Err(crate::board::CHANGED.to_owned()));
        assert_eq!(reads.iter().filter(|read| **read == "fence").count(), 3);
    }

    #[test]
    fn the_look_before_the_paste_fences_its_cursor_after_every_pane_check() {
        for want in [
            Ok(()),
            Err("the rollout's path names another file".to_owned()),
        ] {
            let mut fake = Fake::new();
            fake.frame = WORKING;
            let log = Rc::clone(&fake.log);
            let looked = ready_look(
                &mut fake,
                &Fake::at(Stage::BeforeInput),
                "steer this",
                |_| {
                    log.borrow_mut().push("read");
                    Ok(())
                },
                |(): &()| {
                    log.borrow_mut().push("fence");
                    want.clone()
                },
            );
            assert_eq!(looked.map(|((), _)| ()), want);
            let reads = log.borrow();
            assert_eq!(reads.last(), Some(&"fence"), "{reads:?}");
            assert_eq!(reads[reads.len() - 2], "prompted", "{reads:?}");
        }
    }

    /// The carry with its pre-Enter looks on [`DRAFTED`], each full read
    /// answering from `scans` and each fence from `fences`; every other step
    /// as [`Script`] answers.
    struct Cut {
        script: Script,
        scans: Vec<Since>,
        fences: Fences,
    }

    impl Steps for Cut {
        fn look(&mut self) -> Result<(), String> {
            self.script.look()
        }
        fn mark(&mut self) -> Result<(), String> {
            self.script.mark()
        }
        fn release(&mut self) -> Result<(), String> {
            self.script.release()
        }
        fn stage(&mut self) -> Pasting {
            self.script.stage()
        }
        fn restore(&mut self) -> Result<(), String> {
            self.script.restore()
        }
        fn withdraw(&mut self) -> Result<(), String> {
            self.script.withdraw()
        }
        fn landing(&mut self) -> Result<Landing, String> {
            self.script.step("landing")?;
            drafted_looks(&self.scans, &self.fences).0
        }
        fn enter(&mut self) -> bool {
            self.script.enter()
        }
        fn waited(&mut self) -> bool {
            self.script.waited()
        }
        fn receipt(&mut self, landing: Landing) -> Result<(), String> {
            self.script.receipt(landing)
        }
    }

    #[test]
    fn a_t2_start_after_the_snapshot_pauses_with_no_enter_and_a_live_marker() {
        let mut steady = Cut {
            script: Script::default(),
            scans: vec![Since::Open],
            fences: fences(&[Ok(())]),
        };
        assert_eq!(carry(&mut steady), Carried::Sent, "SETUP");
        // The first look's full read assessed the open turn; T2's start was
        // appended after that read and before its final metadata check, so
        // the fence refuses, and the next look's read finds the newer start.
        let mut moved = Cut {
            script: Script::default(),
            scans: vec![Since::Open, Since::Doubt("a newer turn started")],
            fences: fences(&[Err(crate::board::CHANGED)]),
        };
        assert!(matches!(carry(&mut moved), Carried::Paused(_)));
        let done = &moved.script.done;
        assert!(done.contains(&"mark"), "{done:?}");
        assert!(!done.contains(&"enter"), "{done:?}");
        assert!(!done.contains(&"withdraw"), "{done:?}");
        assert!(!done.contains(&"restore"), "{done:?}");
        assert!(moved.fences.borrow().is_empty(), "every look was fenced");
    }
}
