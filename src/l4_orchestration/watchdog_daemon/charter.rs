//! The orchestrator seat's charter update (D5): one turn that hands a running
//! seat its current rendered instructions when its launch holds an older
//! charter or another render. The lead-role seats of every other session get
//! their own instructions turn from [`context`].

use super::{Cycle, Event, Journal, SeatLaunch, Write, tmux};
use crate::deliver::ComposedReceipt as Receipt;
#[cfg(test)]
use crate::deliver::{Delivered, DeliveryVerification, Failure, Stage};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod context;
mod rules;
pub(crate) use context::{attempt_id, update_head};

/// The first words of the turn, which the seat and its owner read.
const HEAD: &str = "CHARTER UPDATE (ae ";

/// The sentence the first payload line of every update turn carries: the seat
/// takes the new instructions without a turn of its own.
const ADOPT_SILENTLY: &str = "Read the body fully and adopt it silently. Keep your current task and declared state. Do not re-ask the owner or answer a closed question.";

/// The slot the orchestrator seat runs in.
const SLOT: &str = "main";

/// How long the turn waits for a busy seat before it gives up for this cycle.
const DEFER: Duration = Duration::from_secs(10);

/// What the charter step did this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Charter {
    /// Nothing to send, or the seat is not proven.
    Idle,
    /// A turn was attempted: the cycle sends the seat no overview beside it.
    Attempted,
    /// Only this render is held. The charter step may try independent owner
    /// rules before it returns the unresolved claim to the overview.
    RenderHeld,
    /// The current launch holds a claim whose turn is unconfirmed: a charter
    /// claim from before render-scoped claims, or a claim of the current
    /// render. The overview carries the owner's remedy.
    Unresolved,
}

impl Receipt {
    const fn summary(self) -> &'static str {
        match self {
            Self::Landed => "charter update delivered",
            Self::BeforeSubmit => "charter update refused before submit; a later cycle retries",
            Self::Unconfirmed => "charter update unconfirmed; not sent again for this render",
        }
    }
}

/// Settle the claim of render `wanted` for launch `launch` of `slot` by
/// `receipt`: a landed turn becomes the confirmed stamp (with `charter`, the
/// charter that render teaches, for the orchestrator seat), a refusal before
/// submit drops only this claim, and an unconfirmed turn keeps it, so no
/// cycle sends that render to that launch again.
fn settle(
    meta_dir: &Path,
    (slot, launch): (&str, &str),
    wanted: &str,
    charter: Option<u32>,
    receipt: Receipt,
) -> Result<(), crate::meta::RewriteError> {
    match receipt {
        Receipt::Landed => {
            crate::meta::land_instructions(meta_dir, slot, launch, wanted, charter).map(|_| ())
        }
        Receipt::BeforeSubmit => {
            crate::meta::release_instructions(meta_dir, slot, launch, wanted).map(|_| ())
        }
        Receipt::Unconfirmed => Ok(()),
    }
}

/// The address of one proved seat a watchdog turn may reach, from one meta
/// snapshot and this cycle's pane observation.
struct Seat {
    /// The slot the seat runs in: `main`, or `worker.0` of a lead pair.
    slot: &'static str,
    /// The seat's agent name.
    agent: String,
    /// The recorded pane, which this cycle observed in the slot.
    pane: String,
    /// The launch token this cycle's snapshot holds, carried through the
    /// claim, the admission and the stamp.
    launch: String,
    /// The session id the snapshot records, which keys the seat's declarations.
    session_id: String,
}

/// The proved orchestrator seat and its charter rows.
struct Orchestrator {
    /// Its address, in the main slot.
    seat: Seat,
    /// The charter the launch recorded, 1 when it recorded none for itself.
    running: u32,
    /// Whether this launch holds a charter claim (`charter_pending.main`): one
    /// only a core from before render-scoped claims takes, honoured so its
    /// possibly pasted turn is never replayed.
    claimed: bool,
    /// The seat overlay the snapshot records as the local config, proven
    /// by [`crate::meta::dispatcher_proof`]: the one file whose prompt must
    /// teach the current charter.
    overlay: PathBuf,
}

impl Cycle<'_> {
    /// Hand the orchestrator seat its current instructions once per render:
    /// when the seat is proved, its launch holds an older charter or another
    /// render than the one a start renders now, the seat [`admits`] the turn
    /// and the prompt of the seat overlay teaches the current charter. The
    /// turn's body is the whole current render. A render-scoped claim is taken
    /// under the meta lock before the first key; only a refusal the delivery
    /// proves came before any paste drops it, a landed turn turns it into the
    /// stamps, and anything else keeps it, so one render is never sent twice
    /// to one launch while its turn is unconfirmed. A launch holding a charter
    /// claim of an older core gets nothing. A `settling` cycle attempts
    /// nothing.
    ///
    /// # Errors
    ///
    /// Only a failure to write `err`.
    pub(super) fn charter_update(
        &self,
        observed: &[tmux::WatchPane],
        settling: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<Charter> {
        let Some(orchestrator) = self.charter_seat(observed) else {
            return Ok(Charter::Idle);
        };
        if orchestrator.claimed {
            return Ok(Charter::Unresolved);
        }
        if settling || self.helper.asks(SLOT) {
            return Ok(Charter::Idle);
        }
        let seat = &orchestrator.seat;
        let sight = Live {
            meta_dir: self.meta_dir,
            session: self.session,
            server: self.server,
            seat,
            tool: crate::tool::ToolKind::from_binary_name(
                self.agent_bin(SLOT).as_deref().unwrap_or_default(),
            ),
        };
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        let Some(first) = render_or_note(self.meta_dir, SLOT, &sight, Turn::Charter, err)? else {
            return Ok(Charter::Idle);
        };
        let outcome = attempt(
            &journal,
            &orchestrator,
            &sight,
            first,
            || current_render(self.meta_dir, SLOT),
            |reference, compose, err| {
                self.deliver_turn(
                    seat,
                    crate::watchdog::CHARTER_UPDATE_ACTION,
                    reference,
                    compose,
                    err,
                )
            },
            err,
        )?;
        if outcome != Charter::RenderHeld {
            return Ok(outcome);
        }
        // The charter may have started a turn without changing the declaration.
        // Require a positively idle frame even after done. The rules step still
        // proves its own seat and checks admission again just before the paste.
        if admits(&sight, Turn::Charter) && self.rules_update(observed, settling, err)? {
            return Ok(Charter::Attempted);
        }
        Ok(Charter::Unresolved)
    }

    /// The seat a charter turn may reach: the pane this cycle observed in the
    /// main slot passes [`crate::meta::dispatcher_proof`] against a fresh meta
    /// read, the proof the seat's own commands pass, and the cycle's launch
    /// snapshot names the launch that read records.
    fn charter_seat(&self, observed: &[tmux::WatchPane]) -> Option<Orchestrator> {
        if !self.meta_agent {
            return None;
        }
        let root = crate::doors::state_root(crate::shape::current())?;
        let bytes = crate::meta::read_bytes(self.meta_dir).ok()?;
        let mut mains = observed
            .iter()
            .filter(|pane| pane.slot.as_deref() == Some(SLOT));
        let (Some(pane), None) = (mains.next(), mains.next()) else {
            return None;
        };
        let agent = pane.agent.as_deref()?;
        crate::meta::dispatcher_proof(&bytes, &root, SLOT, agent, Some(&pane.pane_id)).ok()?;
        let text = |key: &str| {
            crate::meta::sole_value(&bytes, key)
                .and_then(|value| std::str::from_utf8(value).ok())
                .map(str::to_owned)
        };
        let row = |key: &str| text(&format!("{key}.{SLOT}")).unwrap_or_default();
        let launch = self.snapshot_launch(SLOT, &row("launch_id"))?;
        let running = if row("charter_launch") == launch {
            row("charter").parse::<u32>().unwrap_or(1)
        } else {
            1
        };
        Some(Orchestrator {
            claimed: row("charter_pending") == launch,
            running,
            overlay: PathBuf::from(text(crate::config::LOCAL_CONFIG_KEY)?),
            seat: Seat {
                slot: SLOT,
                agent: agent.to_owned(),
                pane: pane.pane_id.clone(),
                launch,
                session_id: text("session_id").unwrap_or_default(),
            },
        })
    }

    /// The launch this cycle's snapshot holds for `slot`, when it is a nonempty
    /// launch id equal to `recorded`, the one a fresh meta read records.
    fn snapshot_launch(&self, slot: &str, recorded: &str) -> Option<String> {
        match self.launch_ids.iter().find(|(seen, _)| seen == slot) {
            Some((_, SeatLaunch::Id(id))) if !id.is_empty() && id == recorded => Some(id.clone()),
            _ => None,
        }
    }

    /// One composed turn of `action` to the proved pane on this cycle's
    /// server, admitted in process as ae's own leg against the slot and launch
    /// `seat` carries, and its typed receipt. `compose` runs after the
    /// delivery's quiet gate, just before the paste; its `None` pastes nothing.
    fn deliver_turn(
        &self,
        seat: &Seat,
        action: &'static str,
        reference: &str,
        compose: &dyn Fn() -> Option<String>,
        err: &mut impl Write,
    ) -> crate::error::Result<Receipt> {
        let request = crate::deliver::Request {
            dir: self.meta_dir,
            server: self.server,
            pane: &seat.pane,
            logged_target: &seat.agent,
            target_session: self.session,
            pane_slot: seat.slot,
            own_session: self.session,
            action,
            reference,
            actor: crate::watchdog::WATCHDOG_ACTOR,
            body: "",
            shape: crate::deliver::Shape::Context,
            defer: DEFER,
            composed: crate::tool::Composed::NONE,
        };
        let Some(guard) = crate::tracked::admit_leg(&request, (seat.slot, &seat.launch), err)?
        else {
            return Ok(Receipt::BeforeSubmit);
        };
        let Ok(_delivery) = self.hold_delivery(&seat.agent) else {
            return Ok(Receipt::BeforeSubmit);
        };
        let delivery =
            crate::deliver::deliver_composed_checked(&request, Some(&guard), compose, err)?;
        Ok(Receipt::of(delivery.as_ref()))
    }
}

/// The context a start of `slot` of the session at `meta_dir` would render
/// now, or `None` when the seat read refuses: exactly the bytes the confirmed
/// stamp fingerprints.
fn current_render(meta_dir: &Path, slot: &str) -> Option<String> {
    crate::run::current_context(meta_dir, slot)
        .ok()
        .map(|(context, _)| context)
}

/// [`current_render`] at the start of an update step, with the winning prompt
/// that render carries ([`crate::run::current_context`]). A refused render sends
/// nothing and claims nothing, but not silently: when `sight` [`admits`]
/// `turn` at this read, so the refusal alone keeps the turn away, one
/// [`refused_line`] names the slot and the reason.
///
/// # Errors
///
/// Only a failure to write `err`.
fn render_or_note(
    meta_dir: &Path,
    slot: &str,
    sight: &impl Sight,
    turn: Turn,
    err: &mut impl Write,
) -> crate::error::Result<Option<(String, Option<String>)>> {
    match crate::run::current_context(meta_dir, slot) {
        Ok(rendered) => Ok(Some(rendered)),
        Err(why) => {
            if admits(sight, turn) {
                writeln!(err, "{}", refused_line(slot, &why))?;
            }
            Ok(None)
        }
    }
}

/// The diagnostic of a refused render: the slot and the first line of the
/// reason a start of the seat would give, made inert.
fn refused_line(slot: &str, why: &str) -> String {
    format!(
        "ae: watchdog: no instructions update for {slot}: its current render is refused ({})",
        crate::evidence::inert(why.lines().next().unwrap_or_default())
    )
}

/// The first payload line of an update turn: `head` (the turn's first words),
/// the release, `changed`, the silent-adoption sentence and `keeps`, which
/// says what the render replaces and that a held OWNER STANDING RULES block
/// stays in force.
fn head_line(head: &str, changed: &str, keeps: &str) -> String {
    format!(
        "{head}{}): {changed} {ADOPT_SILENTLY} {keeps}",
        crate::shape::VERSION
    )
}

/// The orchestrator's update turn for the whole current `render`.
fn charter_body(render: &str) -> String {
    let head = head_line(
        HEAD,
        "your instructions changed.",
        "These replace your earlier instructions; an OWNER STANDING RULES block you hold stays in force:",
    );
    format!("{head}\n\n{render}")
}

/// One update attempt for the orchestrator seat `orchestrator` with `first`,
/// the current render and the winning prompt it carries, as
/// [`render_or_note`] read them. The render must not be one this launch
/// claimed and never settled: that turn may have been pasted, so the step
/// reports [`Charter::RenderHeld`] for a valid claim on a current charter
/// and [`Charter::Unresolved`] otherwise. The launch is owed the turn when the
/// render is owed ([`crate::meta::instructions_owed`]) or its charter is
/// [`behind`]. The seat must [`admits`] the turn at this early read, the seat
/// overlay must teach the current charter, and so must the prompt of `first`,
/// whose charter a landed turn stamps: the stamped charter is the one the
/// landed bytes teach. Then the render-scoped claim is taken, and `deliver`
/// composes the turn through a closure that reads `render` and `sight` again
/// (the late gate): a render that changed, or a seat that turned busy or
/// changed its declaration, gets nothing pasted, and the refusal before submit
/// releases the claim for a later cycle. The receipt settles the claim and is
/// journaled.
fn attempt<W: Write>(
    journal: &Journal<'_>,
    orchestrator: &Orchestrator,
    sight: &impl Sight,
    first: (String, Option<String>),
    render: impl Fn() -> Option<String>,
    deliver: impl FnOnce(&str, &dyn Fn() -> Option<String>, &mut W) -> crate::error::Result<Receipt>,
    err: &mut W,
) -> crate::error::Result<Charter> {
    let seat = &orchestrator.seat;
    let (rendered, prompt) = first;
    let wanted = crate::run::instructions_fingerprint(&rendered);
    let meta = crate::meta::read_bytes(journal.meta_dir).unwrap_or_default();
    if crate::meta::instructions_unsettled(&meta, seat.slot, &seat.launch, &wanted) {
        if let Some(version) = prompt.as_deref().map(crate::config::charter_version)
            && super::recovery::submitted(
                journal.meta_dir,
                crate::watchdog::CHARTER_UPDATE_ACTION,
                (seat.slot, &seat.launch),
                &charter_body(&rendered),
            )
        {
            if let Err(why) = settle(
                journal.meta_dir,
                (seat.slot, &seat.launch),
                &wanted,
                Some(version),
                Receipt::Landed,
            ) {
                writeln!(
                    err,
                    "ae: watchdog: could not settle the resubmitted charter update ({}); will retry settlement",
                    why.cause()
                )?;
                return Ok(Charter::Unresolved);
            }
            return Ok(Charter::Idle);
        }
        return Ok(held_render(&meta, orchestrator));
    }
    let charter_behind = behind(orchestrator.running);
    if !charter_behind && !crate::meta::instructions_owed(&meta, seat.slot, &seat.launch, &wanted) {
        return Ok(Charter::Idle);
    }
    if !admits(sight, Turn::Charter)
        || crate::session_notice::holds_update(journal.meta_dir, journal.session, seat.slot)
    {
        return Ok(Charter::Idle);
    }
    if charter_prompt(&orchestrator.overlay).is_none() {
        return Ok(Charter::Idle);
    }
    let Some(charter) = prompt
        .as_deref()
        .map(crate::config::charter_version)
        .filter(|version| *version >= crate::config::SEAT_CHARTER_VERSION)
    else {
        return Ok(Charter::Idle);
    };
    match crate::meta::claim_instructions(
        journal.meta_dir,
        seat.slot,
        &seat.launch,
        &wanted,
        charter_behind,
    ) {
        Ok(true) => {}
        Ok(false) => return Ok(Charter::Idle),
        Err(why) => {
            writeln!(
                err,
                "ae: watchdog: could not claim the orchestrator charter update ({}) — not sent",
                why.cause()
            )?;
            return Ok(Charter::Idle);
        }
    }
    let reference = format!(
        "charter-{}-{}",
        crate::time::Timestamp::now().epoch(),
        seat.launch
    );
    let text = charter_body(&rendered);
    let compose = || late_render(&render, &wanted, sight, Turn::Charter, &text);
    let receipt = deliver(&reference, &compose, err)?;
    if let Err(why) = settle(
        journal.meta_dir,
        (seat.slot, &seat.launch),
        &wanted,
        Some(charter),
        receipt,
    ) {
        writeln!(
            err,
            "ae: watchdog: {}, but its claim could not be settled ({}); it is not sent again",
            receipt.summary(),
            why.cause()
        )?;
    }
    journal.record_routed(
        crate::watchdog::CHARTER_UPDATE_ACTION,
        (&seat.agent, seat.slot),
        &reference,
        receipt.summary(),
        err,
    )?;
    Ok(Charter::Attempted)
}

/// Classify the same snapshot that proved this launch and either an open
/// claim for the current bytes or a damaged record. No valid fingerprint is
/// empty, so only damage can also report the empty string as unsettled.
fn held_render(meta: &[u8], orchestrator: &Orchestrator) -> Charter {
    let seat = &orchestrator.seat;
    if behind(orchestrator.running)
        || crate::meta::instructions_unsettled(meta, seat.slot, &seat.launch, "")
    {
        return Charter::Unresolved;
    }
    Charter::RenderHeld
}

/// The late gate of an update turn: `text` when `render` still reads the
/// render whose fingerprint is `wanted` and the seat still [`admits`] the
/// turn at this read, just before the paste; else nothing, so nothing is
/// pasted.
fn late_render(
    render: &impl Fn() -> Option<String>,
    wanted: &str,
    sight: &impl Sight,
    turn: Turn,
    text: &str,
) -> Option<String> {
    render()
        .is_some_and(|now| crate::run::instructions_fingerprint(&now) == wanted)
        .then(|| late_compose(sight, turn, text))
        .flatten()
}
/// What the charter step reads of the seat, fresh at each call: once at the
/// early gate and once more at the late gate, just before the turn is
/// composed.
trait Sight {
    /// The seat's newest declaration in its slot of this session.
    fn declared(&self) -> Option<String>;
    /// The seat's frame.
    fn frame(&self) -> Frame;
}

/// The seat's frame as one fresh capture of its pane shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The tool's input model reads its input box empty, its grammar reads no
    /// running turn, and the same capture shows no human-only prompt or
    /// service wait.
    Idle,
    /// Anything else, or no capture: a running turn, a draft, a drawn prompt.
    Held,
    /// A tool whose frame ae cannot read.
    Unread,
}

/// Which turn a seat is asked to take at both admission checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// An ordinary lead or colead needs only a positively idle frame.
    Instructions,
    /// The orchestrator must also declare `done` or `waiting-user`.
    Charter,
    /// The owner rules update: after `done` on a frame ae cannot read, as
    /// documented, because its checked delivery still refuses a draft or a
    /// busy composer before any paste and no list fact covers the owner rules.
    Rules,
}

/// The late gate: `text` when the seat still [`admits`] `turn` at this read,
/// just before the paste, else nothing, so nothing is pasted.
fn late_compose(sight: &impl Sight, turn: Turn, text: &str) -> Option<String> {
    admits(sight, turn).then(|| text.to_owned())
}

/// Only the orchestrator's turns need a declaration. Check it before spending
/// a pane capture on a turn the declaration would hold.
fn admits(sight: &impl Sight, turn: Turn) -> bool {
    if turn == Turn::Instructions {
        return eligible(None, sight.frame(), turn);
    }
    let declared = sight.declared();
    matches!(declared.as_deref(), Some("done" | "waiting-user"))
        && eligible(declared.as_deref(), sight.frame(), turn)
}

/// A held frame blocks every turn. Only a rules update can reach a tool
/// whose frame ae cannot read, and only after `done`.
fn eligible(declared: Option<&str>, frame: Frame, turn: Turn) -> bool {
    match frame {
        Frame::Idle => {
            turn == Turn::Instructions || matches!(declared, Some("done" | "waiting-user"))
        }
        Frame::Unread => turn == Turn::Rules && declared == Some("done"),
        Frame::Held => false,
    }
}

/// The frame one styled capture shows. `read` is the delivery's own prompt
/// read of that capture. Only a capture whose input box the tool's input model
/// reads empty, with no known prompt drawn, and whose printable rows the tool's
/// grammar classifies idle, is [`Frame::Idle`]: the printable rows alone cannot
/// tell a dim placeholder from the same text typed as a draft. No capture is
/// held.
fn frame_of(
    tool: crate::tool::ToolKind,
    capture: Option<&str>,
    read: &crate::deliver::PromptRead,
    release: &crate::harness_state::Release,
) -> Frame {
    use crate::deliver::region;
    let model = tool.input_model();
    let idle = model.is_modelled()
        && matches!(read, crate::deliver::PromptRead::NoKnownPrompt)
        && capture.is_some_and(|styled| {
            region::occupancy(styled, model) == region::Occupancy::Idle
                && crate::harness_state::classify_seat(&region::plain_text(styled), tool, release)
                    == crate::harness_state::HarnessState::Idle
        });
    if idle { Frame::Idle } else { Frame::Held }
}

/// The live seat: its journal on disk and one capture of its pane.
struct Live<'a> {
    meta_dir: &'a Path,
    session: &'a str,
    server: &'a crate::inventory::ServerId,
    seat: &'a Seat,
    tool: crate::tool::ToolKind,
}

impl Sight for Live<'_> {
    fn declared(&self) -> Option<String> {
        newest_declaration(&super::read_events(self.meta_dir), self.session, self.seat)
    }

    /// One styled capture, taken with the tool's own input model, serves every
    /// half: the delivery's prompt read takes it, the input model reads its box,
    /// and the tool's grammar classifies its printable rows.
    fn frame(&self) -> Frame {
        if !crate::harness_state::observable(self.tool) {
            return Frame::Unread;
        }
        // ONE sample: the capture the prompt read, the box and the grammar take
        // comes with the release proof for those bytes (`autotrust::seat_sample`).
        let seat = crate::autotrust::SampleSeat {
            server: self.server,
            pane: &self.seat.pane,
            dir: self.meta_dir,
            session: self.session,
            slot: self.seat.slot,
            tool: self.tool,
        };
        let ((capture, read), release) = crate::autotrust::seat_sample(&seat, || {
            Some(crate::deliver::prompt_hold(
                self.server,
                &self.seat.pane,
                self.tool.input_model(),
                Some(self.tool),
            ))
        })
        .unwrap_or((
            (None, crate::deliver::PromptRead::Unreadable),
            crate::harness_state::Release::Unproven,
        ));
        frame_of(self.tool, capture.as_deref(), &read, &release)
    }
}

/// Whether ONE fresh capture of the pane of `slot`'s seat shows its input box
/// empty, no running turn and no prompt drawn, by the tool its recorded
/// `binary` names: the frame half of the charter's idle rule, which the colead
/// drop reads. A tool whose frame ae cannot read, or no capture, is not idle.
pub(crate) fn pane_frame_is_idle(
    meta_dir: &Path,
    session: &str,
    server: &crate::inventory::ServerId,
    (slot, agent, pane): (&'static str, &str, &str),
    binary: &str,
) -> bool {
    let seat = Seat {
        slot,
        agent: agent.to_owned(),
        pane: pane.to_owned(),
        launch: String::new(),
        session_id: crate::meta::session_id_in(meta_dir),
    };
    let live = Live {
        meta_dir,
        session,
        server,
        seat: &seat,
        tool: crate::tool::ToolKind::from_binary_name(binary),
    };
    live.frame() == Frame::Idle
}

/// The newest declaration in `events` of the seat in its slot of `session`.
fn newest_declaration(events: &[Event], session: &str, seat: &Seat) -> Option<String> {
    let key = crate::events::SessionKey::new(session, &seat.session_id);
    events
        .iter()
        .rev()
        .find(|event| {
            event.declared_state().is_some()
                && crate::watchdog::event_is_actor_in(event, key, seat.slot, &seat.agent)
        })
        .and_then(Event::declared_state)
        .map(str::to_owned)
}

/// Whether a launch that recorded charter `running` is behind the charter
/// this core teaches, and so owed one update turn.
fn behind(running: u32) -> bool {
    running < crate::config::SEAT_CHARTER_VERSION
}

/// The prompt of the seat overlay at `overlay`, when it teaches the current
/// charter. Only the overlay counts: no other config layer speaks for the seat.
fn charter_prompt(overlay: &Path) -> Option<String> {
    let (_, prompt) = crate::render::prompt_instructions(&[overlay.to_path_buf()])?;
    (crate::config::charter_version(&prompt) >= crate::config::SEAT_CHARTER_VERSION)
        .then_some(prompt)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliver::Unverifiable;

    fn scratch(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-charter-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir");
        std::fs::write(dir.join("meta"), "session=orch\nlaunch_id.main=tok\n")
            .expect("a seat meta");
        dir
    }

    fn meta(dir: &Path) -> String {
        String::from_utf8(crate::meta::read_bytes(dir).expect("the seat meta"))
            .expect("a UTF-8 seat meta")
    }

    fn delivered(verification: DeliveryVerification) -> Delivered {
        Delivered {
            body_file: "/b".to_owned(),
            framed: "f".to_owned(),
            verification,
        }
    }

    #[test]
    fn only_a_refusal_before_any_paste_lets_a_later_cycle_retry() {
        assert_eq!(Receipt::of(None), Receipt::BeforeSubmit);
        assert_eq!(
            Receipt::of(Some(&Ok(delivered(DeliveryVerification::Verified)))),
            Receipt::Landed
        );
        assert_eq!(
            Receipt::of(Some(&Ok(delivered(DeliveryVerification::Unverifiable(
                Unverifiable::PaneUnparseable
            ))))),
            Receipt::Unconfirmed
        );
        let body_file = "/b".to_owned();
        for before in [
            Failure::DeadPane,
            Failure::Obscured,
            Failure::Storage,
            Failure::Lock,
            Failure::NotComposed {
                body_file: body_file.clone(),
                blocker: None,
            },
            crate::deliver::refused(&body_file, Stage::BeforeInput),
        ] {
            assert_eq!(Receipt::of(Some(&Err(before))), Receipt::BeforeSubmit);
        }
        for after in [
            Failure::Unconfirmed {
                body_file: body_file.clone(),
                framed: "f".to_owned(),
                notice: true,
            },
            Failure::Unconfirmed {
                body_file: body_file.clone(),
                framed: "f".to_owned(),
                notice: false,
            },
            Failure::Paste {
                body_file: body_file.clone(),
            },
            crate::deliver::refused(&body_file, Stage::Pasted),
            crate::deliver::refused(&body_file, Stage::Entered),
        ] {
            assert_eq!(Receipt::of(Some(&Err(after))), Receipt::Unconfirmed);
        }
    }

    /// A fixture render fingerprint.
    const WANTED: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn an_unverifiable_submit_keeps_the_claim_and_stamps_no_version() {
        let dir = scratch("unverifiable");
        assert!(crate::meta::claim_instructions(&dir, SLOT, "tok", WANTED, true).expect("claim"));
        let receipt = Receipt::of(Some(&Ok(delivered(DeliveryVerification::Unverifiable(
            Unverifiable::PaneUnparseable,
        )))));
        settle(&dir, (SLOT, "tok"), WANTED, Some(10), receipt).expect("settled");
        let after = meta(&dir);
        assert!(
            after.contains(&format!("instructions_pending.main=tok:{WANTED}\n")),
            "{after}"
        );
        for row in [
            "instructions.main=",
            "charter.main=",
            "charter_launch.main=",
            "charter_pending.main=",
        ] {
            assert!(!after.contains(row), "{row}: {after}");
        }
        assert!(
            !crate::meta::claim_instructions(&dir, SLOT, "tok", WANTED, true)
                .expect("second claim"),
            "the kept claim refuses a second turn of this render to the launch"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The start whose proof an update turn finds, and the one that takes the
    /// seat while the turn is on its way.
    const FIRST: &str = "main:tok:7:TueDec221000002026";
    const SECOND: &str = "main:tok:8:TueDec221001002026";
    const TEXT: &str = "A render.";

    /// Leave the proof of `start`, which has seen [`WANTED`] and nothing else.
    fn prove(dir: &Path, start: &str) {
        let proof = format!(
            "version=1\nsession_id=S\nseat=lead\ntool=claude\nstore=\nlaunch_id=tok\nstart={start}\nconversation=c\norigin={WANTED}\nspend=none\nexposed=\nhanded={WANTED}\nhanded_spend=none\n"
        );
        std::fs::write(crate::policy::files::proof_path(dir, SLOT), proof).expect("a proof");
        assert_eq!(
            crate::policy::files::proved_start(dir, SLOT).as_deref(),
            Some(start)
        );
    }

    /// One instructions attempt of [`TEXT`] for the lead seat of `dir`, which
    /// is proved for [`FIRST`]. `delivery` runs after the late gate let the
    /// turn through, so it stands for everything from the paste on.
    fn update_turn(
        dir: &Path,
        delivery: impl FnOnce() -> crate::error::Result<Receipt>,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        prove(dir, FIRST);
        let journal = Journal {
            meta_dir: dir,
            session: "S",
        };
        let seat = Seat {
            slot: SLOT,
            agent: "lead".to_owned(),
            pane: "%1".to_owned(),
            launch: "tok".to_owned(),
            session_id: String::new(),
        };
        let idle = (Some("done"), Frame::Idle);
        context::attempt(
            &journal,
            &seat,
            &Scripted::new(idle, idle),
            || Some(TEXT.to_owned()),
            |_, compose, _| {
                assert!(compose().is_some(), "the late gate admits the turn");
                delivery()
            },
            err,
        )
    }

    /// Put a directory where the meta lock of `dir` is: nobody can take it.
    fn break_the_lock(dir: &Path) {
        let lock = crate::store::open(dir).meta_lock();
        std::fs::remove_file(&lock).expect("the lock the claim took");
        std::fs::create_dir(&lock).expect("a lock nobody can open");
    }

    /// The text of the file at `path`, which must be there.
    fn text_of(path: &Path) -> String {
        let read = crate::store::read_nofollow_capped(path, 1 << 20);
        let Ok(crate::store::SourceRead::Ready(bytes)) = read else {
            panic!("no {}", path.display())
        };
        String::from_utf8(bytes).expect("text")
    }

    /// The journal rows of `dir` that record `action`.
    fn rows_of(dir: &Path, action: &str) -> Vec<String> {
        text_of(&dir.join("events.jsonl"))
            .lines()
            .filter(|row| row.contains(action))
            .map(str::to_owned)
            .collect()
    }

    /// An error stream whose reader is gone.
    struct Gone;

    impl Write for Gone {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_update_turn_whose_claim_cannot_be_settled_leaves_a_row_that_names_it() {
        let dir = scratch("unsettled");
        let digest = crate::install::sha256_hex(TEXT.as_bytes());
        let mut err = Vec::new();
        let landed = || {
            break_the_lock(&dir);
            Ok(Receipt::Landed)
        };
        assert!(update_turn(&dir, landed, &mut err).expect("a sink"));
        let said = String::from_utf8(err).expect("text");
        let rows = rows_of(&dir, crate::watchdog::INSTRUCTIONS_PROOF_ACTION);
        assert_eq!(rows.len(), 1, "{rows:?}");
        for part in [
            "lead",
            FIRST,
            &digest,
            "could not be settled",
            "may read current",
        ] {
            assert!(rows[0].contains(part), "{part} in {}", rows[0]);
            assert!(said.contains(part), "{part} in {said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_turn_whose_claim_cannot_be_released_warns_of_no_conversation_that_saw_it() {
        let dir = scratch("unreleased");
        let refused = || {
            break_the_lock(&dir);
            Ok(Receipt::BeforeSubmit)
        };
        let mut err = Vec::new();
        assert!(update_turn(&dir, refused, &mut err).expect("a sink"));
        let rows = rows_of(&dir, crate::watchdog::INSTRUCTIONS_PROOF_ACTION);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("could not be settled"), "{}", rows[0]);
        assert!(!rows[0].contains("may read current"), "{}", rows[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refusal takes back only its own attempt's exposure, so no two attempts
    /// may share the name they expose a render under.
    #[test]
    fn each_attempt_exposes_the_render_under_a_name_of_its_own() {
        let dir = scratch("owners");
        let digest = crate::install::sha256_hex(TEXT.as_bytes());
        let exposed = || {
            let proof = text_of(&crate::policy::files::proof_path(&dir, SLOT));
            let row = proof.lines().find_map(|row| row.strip_prefix("exposed="));
            row.expect("the exposures").to_owned()
        };
        let mut names = Vec::new();
        for _ in 0..2 {
            let refused = || {
                names.push(exposed());
                Ok(Receipt::BeforeSubmit)
            };
            assert!(update_turn(&dir, refused, &mut Vec::new()).expect("a sink"));
            assert_eq!(exposed(), "", "the refusal took its exposure back");
        }
        for name in &names {
            assert!(name.starts_with(&format!("{digest}:")), "{name}");
        }
        assert_ne!(names[0], names[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fault_of_the_settlement_is_journaled_also_when_nobody_reads_the_error_stream() {
        let dir = scratch("unheard");
        let landed = || {
            break_the_lock(&dir);
            Ok(Receipt::Landed)
        };
        assert!(update_turn(&dir, landed, &mut Gone).is_err());
        for action in [
            crate::watchdog::INSTRUCTIONS_PROOF_ACTION,
            crate::watchdog::INSTRUCTIONS_UPDATE_ACTION,
        ] {
            let rows = rows_of(&dir, action);
            assert_eq!(rows.len(), 1, "{action}: {rows:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The delivery says on the error stream that it could not confirm a submit,
    /// so it can fail after the paste. The start that took the seat meanwhile
    /// may have read the render then, and must not read current.
    #[test]
    fn a_delivery_that_fails_after_the_paste_still_exposes_its_render_to_the_later_start() {
        let dir = scratch("failed");
        let digest = crate::install::sha256_hex(TEXT.as_bytes());
        let failed = || {
            prove(&dir, SECOND);
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into())
        };
        let mut err = Vec::new();
        assert!(update_turn(&dir, failed, &mut err).is_err());
        let proof = text_of(&crate::policy::files::proof_path(&dir, SLOT));
        for row in [
            format!("start={SECOND}\n"),
            format!("exposed={digest}:kept\n"),
        ] {
            assert!(proof.contains(&row), "{row} in {proof}");
        }
        let rows = rows_of(&dir, crate::watchdog::INSTRUCTIONS_UPDATE_ACTION);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("unconfirmed"), "{}", rows[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_update_turn_holds_the_turn_lock_and_never_goes_out_against_it() {
        let dir = scratch("turnlock");
        let journal = Journal {
            meta_dir: &dir,
            session: "S",
        };
        let seat = Seat {
            slot: SLOT,
            agent: "lead".to_owned(),
            pane: "%1".to_owned(),
            launch: "tok".to_owned(),
            session_id: String::new(),
        };
        let free = || crate::policy::files::turn_lock(&dir, SLOT);
        let turn = || {
            let idle = (Some("done"), Frame::Idle);
            let mut reached = false;
            let attempted = context::attempt(
                &journal,
                &seat,
                &Scripted::new(idle, idle),
                || Some("A render.".to_owned()),
                |_, _, _| {
                    reached = true;
                    assert!(free().is_err(), "held while the text goes out");
                    Ok(Receipt::Landed)
                },
                &mut Vec::new(),
            );
            (attempted.expect("a sink"), reached)
        };
        let before = meta(&dir);
        let refresh = free().expect("the lock is free");
        assert_eq!(turn(), (false, false), "a refresh of the seat holds it");
        assert_eq!(meta(&dir), before, "no claim and no exposure");
        drop(refresh);
        assert_eq!(turn(), (true, true), "a later cycle sends it");
        assert!(free().is_ok(), "and lets go");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const TEMPLATE: &str = include_str!("../../../contrib/aeorchestrator/orchestrator.config");
    /// The measured styled Codex idle frame: a bold `›` and the DIM
    /// placeholder.
    const CODEX_IDLE: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.155.1-200x40.esc");
    /// The placeholder's dim run in [`CODEX_IDLE`].
    const DIM_PLACEHOLDER: &str = "\u{1b}[2mAsk Codex to do anything\u{1b}[0m";
    /// The row above the composer in [`CODEX_IDLE`].
    const CODEX_DONE_ROW: &str = "\u{1b}[2m  done 12:53 PM\u{1b}[0m";
    /// The running turn's row of the measured plain busy frame
    /// `tests/fixtures/harness-state/codex-busy-280x40.txt`.
    const CODEX_WORKING_ROW: &str = "• Working (5m 03s • esc to interrupt)";
    const CLAUDE_IDLE: &str =
        include_str!("../../../tests/fixtures/harness-state/claude-idle-167x40.txt");

    /// [`CODEX_IDLE`] with `from` replaced by `to`, once; the replacement must
    /// hit.
    fn codex_with(from: &str, to: &str) -> String {
        assert!(
            CODEX_IDLE.contains(from),
            "{from:?} is in the measured frame"
        );
        CODEX_IDLE.replacen(from, to, 1)
    }

    /// The frame [`Live`] reads from `capture`: the delivery's prompt read of
    /// the same capture, then [`frame_of`].
    fn frame_read(tool: crate::tool::ToolKind, capture: &str) -> Frame {
        frame_of(
            tool,
            Some(capture),
            &crate::deliver::prompt_read(Some(tool), Some(capture)),
            &crate::harness_state::Release::Unproven,
        )
    }

    /// A sight that declares `declared` at every read and whose frames are real
    /// captures, read as [`Live`] reads one: the first from `early`, every
    /// later one from `late`.
    struct Captured {
        declared: &'static str,
        early: String,
        late: String,
        frames: std::cell::Cell<u32>,
    }

    impl Sight for Captured {
        fn declared(&self) -> Option<String> {
            Some(self.declared.to_owned())
        }

        fn frame(&self) -> Frame {
            let read = self.frames.replace(self.frames.get() + 1);
            let capture = if read == 0 { &self.early } else { &self.late };
            frame_read(crate::tool::ToolKind::Codex, capture)
        }
    }

    /// A sight that answers its first read of each half from `early` and every
    /// later read from `late`.
    struct Scripted {
        early: (Option<&'static str>, Frame),
        late: (Option<&'static str>, Frame),
        declared: std::cell::Cell<u32>,
        frames: std::cell::Cell<u32>,
    }

    impl Scripted {
        fn new(early: (Option<&'static str>, Frame), late: (Option<&'static str>, Frame)) -> Self {
            Self {
                early,
                late,
                declared: std::cell::Cell::new(0),
                frames: std::cell::Cell::new(0),
            }
        }
    }

    impl Sight for Scripted {
        fn declared(&self) -> Option<String> {
            let read = self.declared.replace(self.declared.get() + 1);
            let (declared, _) = if read == 0 { self.early } else { self.late };
            declared.map(str::to_owned)
        }

        fn frame(&self) -> Frame {
            let read = self.frames.replace(self.frames.get() + 1);
            if read == 0 { self.early.1 } else { self.late.1 }
        }
    }

    /// A seat in `dir` whose launch `tok` recorded charter 1, with the
    /// released template as its overlay.
    fn seat_in(dir: &Path) -> Orchestrator {
        let overlay = dir.join("orchestrator.config");
        std::fs::write(&overlay, TEMPLATE).expect("the seat overlay");
        Orchestrator {
            seat: Seat {
                slot: SLOT,
                agent: "lead".to_owned(),
                pane: "%1".to_owned(),
                launch: "tok".to_owned(),
                session_id: String::new(),
            },
            running: 1,
            claimed: false,
            overlay,
        }
    }

    /// A render of `orchestrator`: a core part and its overlay's prompt, as a
    /// start renders the winning `[prompt] instructions`.
    fn render_of(orchestrator: &Orchestrator) -> String {
        format!(
            "A fixture core render. --- Workspace instructions: {}",
            prompt_of(orchestrator)
        )
    }

    /// The winning prompt of `orchestrator`'s overlay.
    fn prompt_of(orchestrator: &Orchestrator) -> String {
        crate::render::prompt_instructions(std::slice::from_ref(&orchestrator.overlay))
            .expect("the overlay teaches a prompt")
            .1
    }

    /// What `attempt` gets as its first read: [`render_of`] and the winning
    /// prompt it carries.
    fn first_of(orchestrator: &Orchestrator) -> (String, Option<String>) {
        (render_of(orchestrator), Some(prompt_of(orchestrator)))
    }

    /// One attempt whose delivery pastes what the late compose returns, as the
    /// checked delivery does past its quiet gate: the text lands, and no text
    /// is a refusal before any paste.
    fn attempt_with(
        dir: &Path,
        orchestrator: &Orchestrator,
        sight: &impl Sight,
    ) -> (Charter, Option<String>) {
        let journal = Journal {
            meta_dir: dir,
            session: "orch",
        };
        let render = render_of(orchestrator);
        let mut pasted = None;
        let charter = attempt(
            &journal,
            orchestrator,
            sight,
            first_of(orchestrator),
            || Some(render.clone()),
            |_, compose, _| {
                pasted = compose();
                Ok(if pasted.is_some() {
                    Receipt::Landed
                } else {
                    Receipt::of(None)
                })
            },
            &mut Vec::new(),
        )
        .expect("the attempt writes its diagnostics");
        (charter, pasted)
    }

    fn summaries(dir: &Path) -> Vec<String> {
        super::super::read_events(dir)
            .into_iter()
            .filter(|event| event.action == crate::watchdog::CHARTER_UPDATE_ACTION)
            .filter_map(|event| event.summary)
            .collect()
    }

    #[test]
    fn a_seat_that_turns_busy_or_redeclares_after_the_early_read_gets_nothing_pasted() {
        let idle = (Some("waiting-user"), Frame::Idle);
        for (tag, late) in [
            ("late-frame", (Some("waiting-user"), Frame::Held)),
            ("late-declaration", (Some("working"), Frame::Idle)),
        ] {
            let dir = scratch(tag);
            let seat = seat_in(&dir);
            let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, late));
            assert_eq!(charter, Charter::Attempted, "{tag}");
            assert_eq!(pasted, None, "{tag}: the late gate composes nothing");
            let after = meta(&dir);
            for row in [
                "charter_pending.main=",
                "instructions_pending.main=",
                "charter.main=",
            ] {
                assert!(!after.contains(row), "{tag}: {row}: {after}");
            }
            assert_eq!(summaries(&dir), [Receipt::BeforeSubmit.summary()], "{tag}");

            let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
            assert_eq!(charter, Charter::Attempted, "{tag}");
            assert!(
                pasted.is_some_and(|text| text.starts_with(HEAD)),
                "{tag}: a later idle cycle delivers"
            );
            let after = meta(&dir);
            let version = crate::config::SEAT_CHARTER_VERSION;
            assert!(
                after.contains(&format!("charter.main={version}\n")),
                "{tag}: {after}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_seat_the_early_read_does_not_admit_is_never_claimed() {
        for early in [
            (Some("waiting-user"), Frame::Held),
            (Some("done"), Frame::Held),
            (Some("waiting-user"), Frame::Unread),
            (Some("done"), Frame::Unread),
            (Some("working"), Frame::Idle),
            (None, Frame::Idle),
        ] {
            let dir = scratch("early");
            let seat = seat_in(&dir);
            let journal = Journal {
                meta_dir: &dir,
                session: "orch",
            };
            let charter = attempt(
                &journal,
                &seat,
                &Scripted::new(early, (Some("done"), Frame::Idle)),
                first_of(&seat),
                || Some(render_of(&seat)),
                |_, _, _| panic!("{early:?} reached the delivery"),
                &mut Vec::new(),
            )
            .expect("no diagnostics");
            assert_eq!(charter, Charter::Idle, "{early:?}");
            let after = meta(&dir);
            for row in ["charter_pending.main=", "instructions_pending.main="] {
                assert!(!after.contains(row), "{early:?}: {row}: {after}");
            }
            assert!(summaries(&dir).is_empty(), "{early:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_idle_frame_admits_both_turns_and_an_unread_tool_admits_only_the_rules_after_done() {
        // (declared, frame, charter admitted, rules admitted)
        for (declared, frame, charter, rules) in [
            (Some("done"), Frame::Idle, true, true),
            (Some("waiting-user"), Frame::Idle, true, true),
            (Some("done"), Frame::Held, false, false),
            (Some("waiting-user"), Frame::Held, false, false),
            (Some("done"), Frame::Unread, false, true),
            (Some("waiting-user"), Frame::Unread, false, false),
            (Some("working"), Frame::Idle, false, false),
            (Some("waiting-agent"), Frame::Idle, false, false),
            (Some("blocked"), Frame::Idle, false, false),
            (Some("working"), Frame::Unread, false, false),
            (None, Frame::Idle, false, false),
            (None, Frame::Unread, false, false),
        ] {
            for (turn, admitted) in [(Turn::Charter, charter), (Turn::Rules, rules)] {
                assert_eq!(
                    eligible(declared, frame, turn),
                    admitted,
                    "{declared:?} {frame:?} {turn:?}"
                );
                let sight = Scripted::new((declared, frame), (declared, frame));
                assert_eq!(
                    admits(&sight, turn),
                    admitted,
                    "{declared:?} {frame:?} {turn:?}"
                );
            }
        }
    }

    #[test]
    fn only_an_idle_capture_with_no_drawn_prompt_is_an_idle_frame() {
        use crate::deliver::{PromptRead, region};
        use crate::tool::{InputModel, ToolKind};
        let drawn = PromptRead::Drawn(crate::watchdog::HumanPrompt {
            kind: crate::watchdog::DialogKind::FolderTrust,
            warnings: Vec::new(),
            question: "Allow this command?".to_owned(),
            keys: "Enter to confirm".to_owned(),
            trust: None,
            dismiss: false,
            differs: None,
        });
        // COMPOSITE: the measured styled idle frame with the measured running
        // turn's row in place of the row above its still empty composer.
        let busy = codex_with(CODEX_DONE_ROW, CODEX_WORKING_ROW);
        assert_eq!(
            region::occupancy(&busy, InputModel::StyleDelimited),
            region::Occupancy::Idle,
            "the running turn's composer is empty"
        );
        let claude_draft = CLAUDE_IDLE.replacen("❯\u{a0}\n", "❯\u{a0}fix the build\n", 1);
        assert_ne!(claude_draft, CLAUDE_IDLE, "the draft is typed into the box");
        for (tool, capture, frame) in [
            (ToolKind::Codex, CODEX_IDLE, Frame::Idle),
            (ToolKind::Claude, CLAUDE_IDLE, Frame::Idle),
            (ToolKind::Codex, busy.as_str(), Frame::Held),
            (ToolKind::Claude, claude_draft.as_str(), Frame::Held),
        ] {
            assert_eq!(frame_read(tool, capture), frame, "{tool:?} {capture:?}");
        }
        // The printable rows alone carry no style for the input model to read.
        assert_eq!(
            frame_read(ToolKind::Codex, &region::plain_text(CODEX_IDLE)),
            Frame::Held
        );
        for read in [drawn, PromptRead::CodexServiceWait, PromptRead::Unreadable] {
            assert_eq!(
                frame_of(
                    ToolKind::Codex,
                    Some(CODEX_IDLE),
                    &read,
                    &crate::harness_state::Release::Unproven,
                ),
                Frame::Held,
                "{read:?}"
            );
        }
        assert_eq!(
            frame_of(
                ToolKind::Codex,
                None,
                &PromptRead::NoKnownPrompt,
                &crate::harness_state::Release::Unproven,
            ),
            Frame::Held
        );
    }

    #[test]
    fn a_draft_typed_like_the_dim_placeholder_is_held_at_the_late_gate() {
        use crate::deliver::{PromptRead, region};
        use crate::tool::{InputModel, ToolKind};
        let tool = ToolKind::Codex;
        // The placeholder's own cells, typed: its dim run without the dim.
        let draft = codex_with(DIM_PLACEHOLDER, "Ask Codex to do anything");
        let plain = region::plain_text(CODEX_IDLE);
        assert_eq!(
            region::plain_text(&draft),
            plain,
            "identical printable rows"
        );
        assert_eq!(
            crate::harness_state::classify(&plain, tool),
            crate::harness_state::HarnessState::Idle
        );
        for capture in [CODEX_IDLE, draft.as_str()] {
            assert_eq!(
                crate::deliver::prompt_read(Some(tool), Some(capture)),
                PromptRead::NoKnownPrompt
            );
        }
        let model = InputModel::StyleDelimited;
        assert_eq!(tool.input_model(), model);
        assert_eq!(
            region::occupancy(CODEX_IDLE, model),
            region::Occupancy::Idle
        );
        assert_eq!(
            region::occupancy(&draft, model),
            region::Occupancy::Occupied
        );
        assert_eq!(frame_read(tool, CODEX_IDLE), Frame::Idle);
        assert_eq!(frame_read(tool, &draft), Frame::Held);

        let dir = scratch("draft");
        let seat = seat_in(&dir);
        let typed = Captured {
            declared: "waiting-user",
            early: CODEX_IDLE.to_owned(),
            late: draft,
            frames: std::cell::Cell::new(0),
        };
        let (charter, pasted) = attempt_with(&dir, &seat, &typed);
        assert_eq!(charter, Charter::Attempted);
        assert_eq!(
            pasted, None,
            "the late gate composes nothing over the draft"
        );
        assert_eq!(typed.frames.get(), 2, "each gate read one frame");
        let after = meta(&dir);
        assert!(!after.contains("charter_pending.main="), "{after}");
        assert!(!after.contains("charter.main="), "{after}");
        assert_eq!(summaries(&dir), [Receipt::BeforeSubmit.summary()]);

        let idle = Captured {
            declared: "waiting-user",
            early: CODEX_IDLE.to_owned(),
            late: CODEX_IDLE.to_owned(),
            frames: std::cell::Cell::new(0),
        };
        let (_, pasted) = attempt_with(&dir, &seat, &idle);
        assert!(
            pasted.is_some_and(|text| text.starts_with(HEAD)),
            "the placeholder at both gates gets the turn"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The seat in Fast mode (codex 0.177.4, `-c service_tier=priority`) draws
    /// the tier word after the effort in its footer. Measured styled frames,
    /// provenance in tests/fixtures/codex-composer/README.md.
    const FAST_IDLE: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-fast-0.177.4-199x39.esc");
    const FAST_BUSY: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-busy-fast-0.177.4-199x39.esc");

    #[test]
    fn a_fast_mode_codex_seat_at_an_empty_box_after_done_gets_the_charter_once() {
        use crate::deliver::{PromptRead, region};
        use crate::tool::{InputModel, ToolKind};
        let tool = ToolKind::Codex;
        let unlisted = FAST_IDLE.replacen("medium fast", "medium turbo", 1);
        assert_ne!(unlisted, FAST_IDLE, "premise: the tier word is replaced");
        let typed = FAST_IDLE.replacen(
            "\u{1b}[2mAsk Codex to do anything\u{1b}[0m",
            "Ask Codex to do anything",
            1,
        );
        assert_ne!(typed, FAST_IDLE, "premise: the placeholder is typed");
        // The halves the frame is made of, for the real Fast-mode idle capture.
        let model = InputModel::StyleDelimited;
        let halves = (
            crate::deliver::prompt_read(Some(tool), Some(FAST_IDLE)),
            region::occupancy(FAST_IDLE, model),
            crate::harness_state::classify_seat(
                &region::plain_text(FAST_IDLE),
                tool,
                &crate::harness_state::Release::Unproven,
            ),
        );
        // The frame the charter step reads of each capture, and what one
        // attempt of a seat that declared `done` does with the idle one. Both
        // outcomes are read before either is judged.
        let frames = [FAST_IDLE, FAST_BUSY, unlisted.as_str(), typed.as_str()]
            .map(|capture| frame_read(tool, capture));
        let dir = scratch("fast-tier");
        let seat = seat_in(&dir);
        let at_rest = Captured {
            declared: "done",
            early: FAST_IDLE.to_owned(),
            late: FAST_IDLE.to_owned(),
            frames: std::cell::Cell::new(0),
        };
        let (charter, pasted) = attempt_with(&dir, &seat, &at_rest);
        let after = meta(&dir);
        let version = crate::config::SEAT_CHARTER_VERSION;
        // ONE assertion, so a failing run reports every value at once.
        assert_eq!(
            (
                halves,
                frames,
                charter,
                pasted.is_some_and(|text| text.starts_with(HEAD))
            ),
            (
                (
                    PromptRead::NoKnownPrompt,
                    region::Occupancy::Idle,
                    crate::harness_state::HarnessState::Idle
                ),
                [Frame::Idle, Frame::Held, Frame::Held, Frame::Held],
                Charter::Attempted,
                true
            ),
            "the box is empty, no prompt is drawn and the grammar reads idle; the frame is \
             idle at rest, held while busy, with an unlisted tier word and over a typed draft; \
             one attempt after `done` delivers the charter"
        );
        assert!(
            after.contains(&format!("charter.main={version}\n")),
            "the landed turn stamps the version: {after}"
        );
        assert_eq!(summaries(&dir), [Receipt::Landed.summary()]);
        assert_eq!(at_rest.frames.get(), 2, "each gate read one frame");
        let _ = std::fs::remove_dir_all(&dir);

        // A turn running on the same seat is never interrupted.
        let dir = scratch("fast-tier-busy");
        let seat = seat_in(&dir);
        let working = Captured {
            declared: "done",
            early: FAST_BUSY.to_owned(),
            late: FAST_BUSY.to_owned(),
            frames: std::cell::Cell::new(0),
        };
        let journal = Journal {
            meta_dir: &dir,
            session: "orch",
        };
        let charter = attempt(
            &journal,
            &seat,
            &working,
            first_of(&seat),
            || Some(render_of(&seat)),
            |_, _, _| panic!("a busy Fast-mode seat reached the delivery"),
            &mut Vec::new(),
        )
        .expect("no diagnostics");
        assert_eq!(charter, Charter::Idle);
        let after = meta(&dir);
        assert!(!after.contains("charter_pending.main="), "{after}");
        assert!(!after.contains("instructions_pending.main="), "{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// codex 0.180.0 draws its footer's model with a space (`GPT-6.2 Sol high`,
    /// 0.179.0 drew `GPT-6.2-Sol high`). Measured styled frames, provenance in
    /// tests/fixtures/codex-composer/README.md.
    const SPACED_IDLE: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.180.0-199x39.esc");
    const SPACED_BUSY: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-busy-0.180.0-199x39.esc");

    #[test]
    fn a_0_180_0_codex_seat_with_a_spaced_model_name_after_done_gets_the_charter_once() {
        let tool = crate::tool::ToolKind::Codex;
        let unlisted = SPACED_IDLE.replacen("GPT-6.2 Sol", "GPT-9 Foo", 1);
        assert_ne!(unlisted, SPACED_IDLE, "premise: the model is replaced");
        let frames =
            [SPACED_IDLE, SPACED_BUSY, unlisted.as_str()].map(|capture| frame_read(tool, capture));
        let dir = scratch("spaced-model");
        let seat = seat_in(&dir);
        let at_rest = Captured {
            declared: "done",
            early: SPACED_IDLE.to_owned(),
            late: SPACED_IDLE.to_owned(),
            frames: std::cell::Cell::new(0),
        };
        let (charter, pasted) = attempt_with(&dir, &seat, &at_rest);
        // ONE assertion, so a failing run reports every value at once.
        assert_eq!(
            (
                frames,
                charter,
                pasted.is_some_and(|text| text.starts_with(HEAD))
            ),
            (
                [Frame::Idle, Frame::Held, Frame::Held],
                Charter::Attempted,
                true
            ),
            "the empty box reads idle at rest, held while busy and with a model that is \
             not on the list; one attempt after `done` delivers the charter"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tool_whose_frame_ae_cannot_read_is_unread_without_a_capture() {
        let tool = crate::tool::ToolKind::Muse;
        assert!(!crate::harness_state::observable(tool));
        let dir = scratch("unread");
        let seat = seat_in(&dir);
        let server = crate::inventory::ServerId::Selected(crate::meta::Selector::Name(
            "ae-charter-no-such-server".to_owned(),
        ));
        let live = Live {
            meta_dir: &dir,
            session: "orch",
            server: &server,
            seat: &seat.seat,
            tool,
        };
        assert_eq!(live.frame(), Frame::Unread);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launch at version 15 is owed the charter-16 update; one at 11 gets it once.
    /// A launch at version 16 already holding that render gets no update.
    #[test]
    fn a_launch_at_charter_11_gets_the_owner_instruction_charter_once() {
        let marker = "One clear owner instruction is enough for every act it names, a push, a merge, a release or a deletion included.";
        let retired = "Never relay a pane attestation for an act that needs proof.";
        assert_eq!(crate::config::charter_version(TEMPLATE), 16);
        assert!(behind(11), "a launch stamped 11 is owed the update");
        assert!(behind(12), "a launch stamped 12 is owed the update");
        assert!(behind(13), "a launch stamped 13 is owed the update");
        assert!(behind(14), "a launch stamped 14 is owed the update");
        assert!(behind(15), "a launch stamped 15 is owed the update");
        assert!(!behind(16), "a launch stamped 16 is owed nothing");
        let idle = (Some("waiting-user"), Frame::Idle);
        let dir = scratch("v11-to-v16");
        std::fs::write(
            dir.join("meta"),
            "session=orch\nlaunch_id.main=tok\ncharter.main=11\ncharter_launch.main=tok\n",
        )
        .expect("a launch stamped at charter 11");
        let seat = Orchestrator {
            running: 11,
            ..seat_in(&dir)
        };
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(charter, Charter::Attempted);
        let pasted = pasted.unwrap_or_default();
        assert!(pasted.starts_with(HEAD), "{pasted}");
        assert_eq!(pasted.matches(marker).count(), 1, "{pasted}");
        assert!(!pasted.contains(retired), "{pasted}");
        assert!(
            pasted.contains("`⟦ae:changes <n>⟧`"),
            "the turn teaches the change tag: {pasted}"
        );
        assert!(
            pasted.lines().next().is_some_and(
                |head| head.contains("OWNER STANDING RULES") && head.contains("stays in force")
            ),
            "the first line keeps a held rules block in force: {pasted}"
        );
        let after = meta(&dir);
        assert!(after.contains("charter.main=16\n"), "{after}");
        assert!(!after.contains("charter.main=11\n"), "{after}");
        // The next cycle reads the seat afresh: its launch now holds charter
        // 16 and this render.
        let seat = Orchestrator {
            running: 16,
            ..seat_in(&dir)
        };
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(
            charter,
            Charter::Idle,
            "the stamped launch is never claimed again"
        );
        assert_eq!(pasted, None);
        let _ = std::fs::remove_dir_all(&dir);

        let dir = scratch("v16-current");
        let seat = Orchestrator {
            running: 16,
            ..seat_in(&dir)
        };
        let held = crate::run::instructions_fingerprint(&render_of(&seat));
        std::fs::write(
            dir.join("meta"),
            format!(
                "session=orch\nlaunch_id.main=tok\ncharter.main=16\ncharter_launch.main=tok\n\
                 instructions.main=tok:{held}\n"
            ),
        )
        .expect("a launch stamped at charter 16 that holds the current render");
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(charter, Charter::Idle);
        assert_eq!(pasted, None);
        assert!(summaries(&dir).is_empty(), "nothing is journaled");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The other cell of the owed-or-behind gate: the launch holds this very
    /// render confirmed, so the render owes nothing, but its charter is 13. The
    /// charter debt alone sends the turn, and the landed turn stamps 16.
    #[test]
    fn a_launch_that_holds_the_render_but_an_older_charter_still_gets_the_turn() {
        let idle = (Some("done"), Frame::Idle);
        let dir = scratch("v13-held");
        let seat = Orchestrator {
            running: 13,
            ..seat_in(&dir)
        };
        let held = crate::run::instructions_fingerprint(&render_of(&seat));
        let before = format!(
            "session=orch\nlaunch_id.main=tok\ncharter.main=13\ncharter_launch.main=tok\n\
             instructions.main=tok:{held}\n"
        );
        std::fs::write(dir.join("meta"), &before).expect("a charter-13 launch holding this render");
        assert!(
            !crate::meta::instructions_owed(before.as_bytes(), SLOT, "tok", &held),
            "the render alone owes nothing"
        );
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(charter, Charter::Attempted);
        assert!(pasted.is_some_and(|text| text.starts_with(HEAD)));
        let after = meta(&dir);
        assert!(after.contains("charter.main=16\n"), "{after}");
        assert!(
            after.contains(&format!("instructions.main=tok:{held}\n")),
            "{after}"
        );
        assert!(!after.contains("instructions_pending.main="), "{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owed cell with no charter debt: the launch holds charter 16 and
    /// another render confirmed. The owed render alone sends the turn, and
    /// the landed turn stamps it in place of the old one.
    #[test]
    fn a_current_charter_launch_holding_another_render_gets_the_turn() {
        let idle = (Some("done"), Frame::Idle);
        let dir = scratch("v16-other");
        let seat = Orchestrator {
            running: 16,
            ..seat_in(&dir)
        };
        let old = "0".repeat(64);
        std::fs::write(
            dir.join("meta"),
            format!(
                "session=orch\nlaunch_id.main=tok\ncharter.main=16\ncharter_launch.main=tok\n\
                 instructions.main=tok:{old}\n"
            ),
        )
        .expect("a charter-16 launch holding another render");
        let wanted = crate::run::instructions_fingerprint(&render_of(&seat));
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(charter, Charter::Attempted);
        assert!(pasted.is_some_and(|text| text.starts_with(HEAD)));
        let after = meta(&dir);
        assert!(
            after.contains(&format!("instructions.main=tok:{wanted}\n")),
            "{after}"
        );
        assert!(!after.contains(&old), "{after}");
        assert!(after.contains("charter.main=16\n"), "{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A customised prompt that lacks the current charter marker owes a render
    /// too, but the step sends nothing and claims nothing: such a seat reads a
    /// changed render, such as a new OPERATING RULES section, only at its next
    /// launch or after the owner refreshes its charter. Pinned unchanged.
    #[test]
    fn a_markerless_custom_prompt_with_an_owed_render_gets_no_turn() {
        let idle = (Some("done"), Frame::Idle);
        let dir = scratch("custom-prompt");
        let version = crate::config::SEAT_CHARTER_VERSION;
        let seat = Orchestrator {
            running: version,
            ..seat_in(&dir)
        };
        std::fs::write(&seat.overlay, "[prompt]\ninstructions = my own charter\n")
            .expect("a customised overlay");
        let old = "0".repeat(64);
        std::fs::write(
            dir.join("meta"),
            format!(
                "session=orch\nlaunch_id.main=tok\ncharter.main={version}\ncharter_launch.main=tok\n\
                 instructions.main=tok:{old}\n"
            ),
        )
        .expect("a current-charter launch holding another render");
        let before = meta(&dir);
        let (charter, pasted) = attempt_with(&dir, &seat, &Scripted::new(idle, idle));
        assert_eq!(charter, Charter::Idle);
        assert!(pasted.is_none());
        assert_eq!(meta(&dir), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_landed_turn_stamps_and_a_refused_one_frees_the_claim() {
        let dir = scratch("settle");
        let version = crate::config::SEAT_CHARTER_VERSION;
        let claim = |launch, behind| {
            crate::meta::claim_instructions(&dir, SLOT, launch, WANTED, behind).expect("claim")
        };
        let settled = |receipt| {
            settle(&dir, (SLOT, "tok"), WANTED, Some(version), receipt).expect("settled");
        };
        assert!(claim("tok", true));
        settled(Receipt::BeforeSubmit);
        assert!(!meta(&dir).contains("instructions_pending.main="));
        assert!(claim("tok", true), "a released claim may be taken again");
        settled(Receipt::Landed);
        let after = meta(&dir);
        assert!(
            after.contains(&format!("charter.main={version}\n")),
            "{after}"
        );
        assert!(after.contains("charter_launch.main=tok\n"), "{after}");
        assert!(
            after.contains(&format!("instructions.main=tok:{WANTED}\n")),
            "{after}"
        );
        assert!(!after.contains("instructions_pending.main="), "{after}");
        assert!(
            !claim("tok", false),
            "a launch that holds the render is never claimed again"
        );
        assert!(
            !claim("other", true),
            "a launch the meta no longer records is never claimed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_render_sends_nothing_and_names_the_slot_and_reason_to_an_admitting_seat() {
        let dir = scratch("refused");
        let before = meta(&dir);
        let why = crate::run::current_context(&dir, "worker.0")
            .expect_err("a meta with no seat in the slot refuses the render");
        let reason = why.lines().next().expect("a refusal reason");
        let idle = (Some("done"), Frame::Idle);
        let mut err = Vec::new();
        let rendered = render_or_note(
            &dir,
            "worker.0",
            &Scripted::new(idle, idle),
            Turn::Charter,
            &mut err,
        )
        .expect("the diagnostic stream");
        assert_eq!(rendered, None, "a refused render sends nothing");
        let text = String::from_utf8(err).expect("a UTF-8 diagnostic");
        assert_eq!(
            text,
            format!(
                "ae: watchdog: no instructions update for worker.0: its current render is refused ({reason})\n"
            ),
        );
        assert_eq!(meta(&dir), before, "a refused render claims nothing");

        let busy = (Some("working"), Frame::Held);
        let mut quiet = Vec::new();
        let rendered = render_or_note(
            &dir,
            "worker.0",
            &Scripted::new(busy, busy),
            Turn::Charter,
            &mut quiet,
        )
        .expect("the diagnostic stream");
        assert_eq!(rendered, None);
        assert!(
            quiet.is_empty(),
            "a seat that would not admit the turn gets no line: {}",
            String::from_utf8_lossy(&quiet)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The overlay teaches the current charter in both cases; only the first
    /// read differs. Stale bytes whose own winning prompt teaches an older
    /// charter send nothing and claim nothing, even when the late read returns
    /// the same bytes; current bytes with their current prompt land and stamp
    /// the charter those bytes teach.
    #[test]
    fn the_stamped_charter_is_the_one_the_landed_render_teaches() {
        let idle = (Some("done"), Frame::Idle);
        let current = crate::config::SEAT_CHARTER_VERSION;
        for stale in [true, false] {
            let dir = scratch(&format!("teaches-{stale}"));
            let seat = seat_in(&dir);
            assert!(
                charter_prompt(&seat.overlay).is_some(),
                "the overlay is current"
            );
            let (rendered, prompt) = if stale {
                let old = dir.join("v13-orchestrator.config");
                std::fs::write(
                    &old,
                    include_str!("../../../tests/fixtures/orchestrator/v2026.12.90.config"),
                )
                .expect("write v13 template");
                let prompt = crate::render::prompt_instructions(std::slice::from_ref(&old))
                    .expect("v13 template teaches a prompt")
                    .1;
                assert_eq!(crate::config::charter_version(&prompt), 13);
                (
                    format!("A fixture core render. --- Workspace instructions: {prompt}"),
                    prompt,
                )
            } else {
                (render_of(&seat), prompt_of(&seat))
            };
            assert!(rendered.contains(&prompt), "the bytes carry their prompt");
            let journal = Journal {
                meta_dir: &dir,
                session: "orch",
            };
            let late = rendered.clone();
            let mut pasted = None;
            let charter = attempt(
                &journal,
                &seat,
                &Scripted::new(idle, idle),
                (rendered, Some(prompt)),
                || Some(late.clone()),
                |_, compose, _| {
                    pasted = compose();
                    Ok(if pasted.is_some() {
                        Receipt::Landed
                    } else {
                        Receipt::of(None)
                    })
                },
                &mut Vec::new(),
            )
            .expect("the attempt writes its diagnostics");
            let after = meta(&dir);
            if stale {
                assert_eq!(charter, Charter::Idle);
                assert_eq!(pasted, None);
                for row in [
                    "instructions_pending.main=",
                    "instructions.main=",
                    "charter.main=",
                ] {
                    assert!(!after.contains(row), "{row}: {after}");
                }
                assert!(summaries(&dir).is_empty());
            } else {
                assert_eq!(charter, Charter::Attempted);
                assert!(pasted.is_some_and(|text| text.contains(&late)));
                assert!(
                    after.contains(&format!("charter.main={current}\n")),
                    "{after}"
                );
                assert!(after.contains("charter_launch.main=tok\n"), "{after}");
                assert!(!after.contains("instructions_pending.main="), "{after}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A cycle's launch snapshot counts only while a fresh meta read records
    /// the same nonempty launch: a replaced launch (snapshot old, recorded
    /// new), an empty id, an unproven one or another slot's yields nothing,
    /// and only the same launch yields itself.
    #[test]
    fn only_a_snapshot_equal_to_the_recorded_launch_names_the_seat() {
        let dir = scratch("snapshot");
        let helper = super::super::SendHelper::for_session(&dir);
        let server = crate::inventory::ServerId::Ambient;
        let cycle_with = |launch_ids: Vec<(String, SeatLaunch)>| Cycle {
            knobs: super::super::Knobs::default(),
            meta_dir: &dir,
            helper: &helper,
            server: &server,
            session: "orch",
            goal: None,
            roster: Vec::new(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: true,
            launch_ids,
            started: None,
            settled: None,
        };
        let id = |slot: &str, launch: &str| (slot.to_owned(), SeatLaunch::Id(launch.to_owned()));
        for (case, launch_ids, recorded) in [
            ("replaced", vec![id(SLOT, "old")], "new"),
            ("empty", vec![id(SLOT, "")], ""),
            (
                "unproven",
                vec![(SLOT.to_owned(), SeatLaunch::Unproven("empty"))],
                "tok",
            ),
            ("other slot", vec![id("worker.0", "tok")], "tok"),
        ] {
            assert_eq!(
                cycle_with(launch_ids).snapshot_launch(SLOT, recorded),
                None,
                "{case}"
            );
        }
        assert_eq!(
            cycle_with(vec![id("worker.0", "w"), id(SLOT, "tok")]).snapshot_launch(SLOT, "tok"),
            Some("tok".to_owned()),
            "the same launch names the seat"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
