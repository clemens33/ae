//! The ONE answerer of a measured folder-trust modal: at most one arrow and
//! one Enter per tool start, under the pane's send-lock.
//!
//! [`crate::autotrust`] proves the seat and keeps the records; this is the
//! only place a key is sent for it. The order is the contract: two equal
//! reads, a proof, a durable reservation read back, then — only if trust-yes
//! is not selected — one arrow and two more equal reads proving trust-yes,
//! then Enter. Every key re-proves first and is recorded before the next.

use std::io::Write;
use std::time::Duration;

use crate::autotrust::{self, Proof, Seat, fail};
use crate::tmux::Key;
use crate::watchdog::TrustSighting;

/// The gap between the two reads a frame must survive, here and in `reseat`'s
/// stop. Between a key and its redraw, or between Enter and a drawn spinner,
/// the frame is in flight, and one read of it is not proof.
pub(crate) const FRAME_GAP: Duration = Duration::from_secs(1);

/// Reads after the Enter before the modal counts as still drawn.
const GONE_READS: usize = 3;

/// What one attempt did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TrustAnswer {
    /// The modal is gone after the Enter; the recorded summary.
    Trusted(String),
    /// Nothing sent, nothing spent: a later attempt may answer.
    NotYet(String),
    /// Nothing sent: this start is not ae's to answer, or is already spent.
    Declined(String),
    /// The start is spent and the modal was not answered.
    Failed(String),
}

/// What one attempt answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The measured folder-trust modal: trust-yes, then Enter.
    Trust,
    /// The measured info panel, closed with ONE Escape; the newest client
    /// input the caller remembers.
    Panel(Option<i64>),
}

/// Answer `ask` on `seat`'s pane. `err` receives the lines a record could not
/// carry.
pub(crate) fn answer_trust(seat: &Seat<'_>, ask: Ask, err: &mut impl Write) -> TrustAnswer {
    let Some(_held) = super::lock_target(seat.dir, seat.pane, Duration::ZERO) else {
        return TrustAnswer::NotYet("another delivery holds the pane".to_owned());
    };
    let (proof, drawn, arrow) = match opened(seat, ask) {
        Ok(opened) => opened,
        Err(stop) => return stop,
    };
    if let Some(arrow) = arrow {
        if let Err(stop) = press(seat, &proof, &drawn, arrow, err) {
            return stop;
        }
        match steady(seat, true) {
            Ok(after)
                if after.toward_yes.is_none() && after.folder == drawn && proof.covers(&after) => {}
            Ok(_) => {
                return fail(
                    seat,
                    &proof,
                    ("after-nav", "trust-yes is not selected"),
                    err,
                );
            }
            Err(why) => return fail(seat, &proof, ("after-nav", &why), err),
        }
    }
    let (key, still) = match ask {
        Ask::Trust => (
            Key::Enter,
            ("after-enter", "the trust modal is still drawn"),
        ),
        Ask::Panel(_) => (Key::Escape, ("after-escape", "the panel is still drawn")),
    };
    if let Err(stop) = press(seat, &proof, &drawn, key, err) {
        return stop;
    }
    for _ in 0..GONE_READS {
        std::thread::sleep(FRAME_GAP);
        if matches!(read(seat), Frame::Clear) {
            return autotrust::finished(seat, &proof, &drawn, err)
                .map_or_else(TrustAnswer::Failed, TrustAnswer::Trusted);
        }
    }
    fail(seat, &proof, still, err)
}

/// Everything before the first key: two equal reads, the proof, no viewer, and
/// the durable reservation read back. The proof, what was drawn (the folder,
/// or the panel's title) and the arrow onto trust-yes when one is owed.
fn opened(seat: &Seat<'_>, ask: Ask) -> Result<(Proof, String, Option<Key>), TrustAnswer> {
    let (proof, drawn, arrow) = match ask {
        Ask::Trust => {
            let first = steady(seat, false).map_err(TrustAnswer::NotYet)?;
            let proof = autotrust::prove(seat, &first).map_err(TrustAnswer::Declined)?;
            (proof, first.folder, first.toward_yes)
        }
        Ask::Panel(_) => {
            let question = panel(seat).map_err(TrustAnswer::NotYet)?;
            let (_, start) = autotrust::start(seat).map_err(TrustAnswer::Declined)?;
            (start, question, None)
        }
    };
    if let Some(why) = viewer(seat) {
        return Err(TrustAnswer::NotYet(why));
    }
    match ask {
        Ask::Trust => autotrust::reserve(seat, &proof, arrow.is_none()).map(|()| proof),
        Ask::Panel(input) => autotrust::reserve_dismissal(seat, &proof, &drawn, input),
    }
    .map(|proof| (proof, drawn, arrow))
    .map_err(TrustAnswer::Declined)
}

/// Re-prove, press `key`, and record it before anything else is pressed.
fn press(
    seat: &Seat<'_>,
    proof: &Proof,
    folder: &str,
    key: Key,
    err: &mut impl Write,
) -> Result<(), TrustAnswer> {
    let (step, name) = match key {
        Key::Up => ("nav", "Up"),
        Key::Down => ("nav", "Down"),
        Key::Enter => ("enter", "Enter"),
        Key::Escape => ("escape", "Escape"),
        Key::ClearLine | Key::LineEnd | Key::CancelCopyMode => {
            return Err(fail(seat, proof, ("nav", "not an answer key"), err));
        }
    };
    match autotrust::again(seat, proof, folder) {
        Ok(true) => {}
        Ok(false) => return Err(fail(seat, proof, (step, "the seat changed"), err)),
        Err(why) => return Err(fail(seat, proof, (step, &why), err)),
    }
    // Past the reservation a held key cannot wait for a later cycle: the
    // start is spent, so the stop is recorded and the prompt named.
    if let Some(why) = viewer(seat) {
        return Err(fail(seat, proof, (step, &why), err));
    }
    let pressed = crate::transport::send_key(seat.server, seat.pane, key);
    let word = if pressed { "sent" } else { "refused" };
    if let Err(why) = autotrust::record_key(seat, proof, &format!("{name} {word}")) {
        return Err(fail(seat, proof, ("journal", &why.to_string()), err));
    }
    if pressed {
        Ok(())
    } else {
        Err(fail(
            seat,
            proof,
            (step, &format!("tmux refused {name}")),
            err,
        ))
    }
}

/// Why a human may be at the pane: a client viewing it gave input inside
/// [`super::VIEW_GRACE`], and no key of ae's may race theirs.
fn viewer(seat: &Seat<'_>) -> Option<String> {
    held(super::recently_viewed(seat.server, seat.pane))
}

fn held(age: Option<i64>) -> Option<String> {
    age.map(|age| format!("a client viewing the pane gave input {age}s ago"))
}

/// Two reads `FRAME_GAP` apart showing the SAME trust block. `settle` waits
/// one gap first, for a frame a key has just moved.
fn steady(seat: &Seat<'_>, settle: bool) -> Result<TrustSighting, String> {
    if settle {
        std::thread::sleep(FRAME_GAP);
    }
    let Frame::Trust(first) = read(seat) else {
        return Err("no trust modal is drawn".to_owned());
    };
    std::thread::sleep(FRAME_GAP);
    let Frame::Trust(second) = read(seat) else {
        return Err("no trust modal is drawn".to_owned());
    };
    if first == second {
        Ok(second)
    } else {
        Err("the trust modal moved between two reads".to_owned())
    }
}

/// Two reads `FRAME_GAP` apart capturing the SAME whole frame of a dismissable
/// panel, so a body that moves under an unchanged title holds; its title.
fn panel(seat: &Seat<'_>) -> Result<String, String> {
    let shown = || {
        let frame = crate::transport::capture_pane(seat.server, seat.pane)?;
        let prompt = crate::watchdog::answer_prompt(&frame, seat.tool)?;
        prompt.dismiss.then_some((frame, prompt.question))
    };
    let first = shown().ok_or("no dismissable panel is drawn")?;
    std::thread::sleep(FRAME_GAP);
    match shown() {
        Some(second) if second == first => Ok(second.1),
        Some(_) => Err("the panel moved between two reads".to_owned()),
        None => Err("no dismissable panel is drawn".to_owned()),
    }
}

/// One capture, as the answer reads it.
enum Frame {
    /// No prompt only the human may answer is drawn.
    Clear,
    /// The measured trust block.
    Trust(TrustSighting),
    /// Another prompt, or a failed capture — proof of nothing, gone included.
    Neither,
}

fn read(seat: &Seat<'_>) -> Frame {
    let Some(frame) = crate::transport::capture_pane(seat.server, seat.pane) else {
        return Frame::Neither;
    };
    match crate::watchdog::answer_prompt(&frame, seat.tool) {
        None => Frame::Clear,
        Some(found) => found.trust.map_or(Frame::Neither, Frame::Trust),
    }
}

/// The seat an allow-listed account-consent answer is for, and the facts the
/// move proved before it: the client names (never an account identity) and
/// the start the answer is bound to.
pub(crate) struct CopySeat<'a> {
    pub(crate) dir: &'a std::path::Path,
    pub(crate) server: &'a crate::inventory::ServerId,
    pub(crate) pane: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) tool: &'a str,
    pub(crate) actor: &'a str,
    /// The source and target client names the allow-list matched.
    pub(crate) from: &'a str,
    pub(crate) to: &'a str,
}

/// What the allow-listed copy did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CopyAnswer {
    /// The dialog is gone and the same start draws a steady composer on the
    /// same conversation; the copy is journaled.
    Copied,
    /// No key was sent: the dialog holds for the human, for this reason.
    Held(String),
    /// Keys were spent and the copy is not proven; the dialog, or whatever
    /// replaced it, holds for the human.
    Failed(String),
}

/// The journal actions of the copy: the reservation, each key, the proven
/// copy and the unproven one.
pub(crate) const COPY_RESERVED: &str = "account-copy-reserved";
pub(crate) const COPY_KEY: &str = "account-copy-key";
pub(crate) const COPY_DONE: &str = "account-copy";
pub(crate) const COPY_FAILED: &str = "account-copy-failed";

/// Reads after the Enter that may show the steady composer.
const COPY_SETTLE_READS: usize = 4;

/// The start an answer is bound to: the pane's process, the seat's launch
/// generation and its conversation, read again after the Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Start {
    pid: Option<u32>,
    launch: String,
    conversation: String,
}

fn start_of(seat: &CopySeat<'_>) -> Start {
    let bytes = crate::meta::read_bytes(seat.dir).unwrap_or_default();
    let row = |key: &str| {
        crate::meta::first_value(&bytes, &format!("{key}.{}", seat.slot))
            .map_or_else(String::new, |value| {
                String::from_utf8_lossy(value).into_owned()
            })
    };
    Start {
        pid: crate::transport::observe_pane_probe(seat.server, seat.pane)
            .and_then(|probe| probe.pid)
            .and_then(|pane| {
                let table = crate::procs::snapshot()?;
                crate::procs::outer_tool(&table, pane, seat.tool).ok()
            }),
        launch: row("launch_id"),
        conversation: row("harness_session"),
    }
}

/// Two captures `FRAME_GAP` apart, byte-equal, of the whole measured
/// account-consent form; the form. `settle` waits one gap first.
fn copy_pair(seat: &CopySeat<'_>, settle: bool) -> Result<crate::watchdog::AccountForm, String> {
    if settle {
        std::thread::sleep(FRAME_GAP);
    }
    let read =
        || crate::transport::capture_screen(seat.server, seat.pane, crate::tmux::Styling::Plain);
    let first = read().ok_or("the pane could not be read")?;
    std::thread::sleep(FRAME_GAP);
    let second = read().ok_or("the pane could not be read")?;
    if first != second {
        return Err("the account-consent dialog moved between two reads".to_owned());
    }
    crate::watchdog::account_form(&second, seat.tool)
        .ok_or_else(|| "no measured account-consent dialog is drawn".to_owned())
}

/// Append one copy row for `seat`. `Err` when the journal refused it.
fn copy_row(seat: &CopySeat<'_>, action: &str, summary: &str) -> Result<(), String> {
    crate::store::open(seat.dir)
        .append_event(&crate::tracked::event_line(&copy_fields(
            seat, action, summary,
        )))
        .map_err(|why| why.to_string())
}

fn copy_fields<'a>(
    seat: &'a CopySeat<'a>,
    action: &'a str,
    summary: &'a str,
) -> crate::tracked::EventFields<'a> {
    crate::tracked::EventFields {
        ts: crate::time::Timestamp::now(),
        actor: seat.actor,
        action,
        target: seat.agent,
        reference: "",
        actor_slot: "",
        actor_session: "",
        target_slot: seat.slot,
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: seat.pane,
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary,
        body_file: "",
    }
}

/// The durable reservation, at most one per tool start: decided under the
/// journal's lock from the journal as it stands, so a second attempt on the
/// same start finds the first and sends nothing.
fn reserve_copy(seat: &CopySeat<'_>, start: &Start) -> Result<(), String> {
    let key = format!(
        "start {}:{}:{}",
        seat.slot,
        start.launch,
        start.pid.map_or_else(String::new, |pid| pid.to_string())
    );
    let summary = format!("{key}: {} -> {}", seat.from, seat.to);
    let line = crate::tracked::event_line(&copy_fields(seat, COPY_RESERVED, &summary));
    let decided = crate::store::open(seat.dir).append_event_decided(|read| match read {
        crate::store::SourceRead::Absent => Ok(line),
        crate::store::SourceRead::Ready(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            if text.lines().any(|row| {
                row.contains(&format!("\"action\":\"{COPY_RESERVED}\""))
                    && row.contains(&format!("{key}:"))
            }) {
                Err("this start already spent its answer".to_owned())
            } else {
                Ok(line)
            }
        }
        _ => Err("the journal cannot be read".to_owned()),
    });
    match decided {
        Ok(Ok(())) => Ok(()),
        Ok(Err(why)) => Err(why),
        Err(why) => Err(format!("the reservation was not written ({why})")),
    }
}

/// Answer the measured account-consent dialog on `seat` with its copy option:
/// two equal reads of the whole measured form, no client input, a durable
/// reservation, Down to the copy option only (never Up, never a digit), two
/// more equal reads proving the copy option selected, Enter, then two equal
/// reads of a steady composer on the same start and conversation. Every key is
/// journaled before the next; anything unproven after the reservation fails
/// closed and the dialog holds for the human.
pub(crate) fn answer_copy(seat: &CopySeat<'_>) -> CopyAnswer {
    let Some(_held) = super::lock_target(seat.dir, seat.pane, Duration::ZERO) else {
        return CopyAnswer::Held("another delivery holds the pane".to_owned());
    };
    let form = match copy_pair(seat, false) {
        Ok(form) => form,
        Err(why) => return CopyAnswer::Held(why),
    };
    if let Some(why) = held(super::recently_viewed(seat.server, seat.pane)) {
        return CopyAnswer::Held(why);
    }
    let start = start_of(seat);
    if let Err(why) = reserve_copy(seat, &start) {
        return CopyAnswer::Held(why);
    }
    let failed = |why: &str| {
        let _ = copy_row(seat, COPY_FAILED, why);
        CopyAnswer::Failed(why.to_owned())
    };
    let mut selected = form.selected;
    while selected < form.copy {
        if let Err(why) = copy_key(seat, Key::Down) {
            return failed(&why);
        }
        match copy_pair(seat, true) {
            Ok(now) if now.selected == selected + 1 && now.copy == form.copy => {
                selected = now.selected;
            }
            Ok(_) => return failed("the selection did not move to the next option"),
            Err(why) => return failed(&why),
        }
    }
    // The copy option's own pair, re-read even when no Down was owed.
    match copy_pair(seat, false) {
        Ok(now) if now.selected == form.copy => {}
        Ok(_) => return failed("the copy option is not selected"),
        Err(why) => return failed(&why),
    }
    if let Err(why) = copy_key(seat, Key::Enter) {
        return failed(&why);
    }
    for _ in 0..COPY_SETTLE_READS {
        if copy_settled(seat) {
            if start_of(seat) != start {
                return failed("the start or the conversation changed after the Enter");
            }
            let summary = format!("{} -> {}: copy and continue", seat.from, seat.to);
            return match copy_row(seat, COPY_DONE, &summary) {
                Ok(()) => CopyAnswer::Copied,
                Err(why) => failed(&format!("the copy was not journaled ({why})")),
            };
        }
    }
    failed("no steady composer followed the Enter")
}

/// Re-check client input, press `key`, and journal it before anything else.
fn copy_key(seat: &CopySeat<'_>, key: Key) -> Result<(), String> {
    if let Some(why) = held(super::recently_viewed(seat.server, seat.pane)) {
        return Err(why);
    }
    let name = if key == Key::Enter { "Enter" } else { "Down" };
    let pressed = crate::transport::send_key(seat.server, seat.pane, key);
    let word = if pressed { "sent" } else { "refused" };
    copy_row(seat, COPY_KEY, &format!("{name} {word}"))?;
    if pressed {
        Ok(())
    } else {
        Err(format!("tmux refused {name}"))
    }
}

/// Two equal reads `FRAME_GAP` apart of a drawn composer and no human prompt.
fn copy_settled(seat: &CopySeat<'_>) -> bool {
    let input = crate::tool::ToolKind::from_binary_name(seat.tool)
        .adapter()
        .input;
    let ready = |frame: &str| {
        crate::watchdog::answer_prompt(frame, seat.tool).is_none()
            && super::region::composer_drawn(frame, input.model, input.composed)
    };
    std::thread::sleep(FRAME_GAP);
    let Some(first) =
        crate::transport::capture_screen(seat.server, seat.pane, crate::tmux::Styling::Plain)
    else {
        return false;
    };
    std::thread::sleep(FRAME_GAP);
    let Some(second) =
        crate::transport::capture_screen(seat.server, seat.pane, crate::tmux::Styling::Plain)
    else {
        return false;
    };
    first == second && ready(&second)
}

#[cfg(test)]
mod tests {
    /// Plan E11: client input inside `VIEW_GRACE` sends no key. The gate is
    /// asked under the send-lock before the reservation (a hold spends
    /// nothing) and again before every key, ahead of the send.
    #[test]
    fn client_input_inside_view_grace_holds_every_trust_key() {
        assert_eq!(super::held(None), None);
        let why = super::held(Some(0)).expect("input just now holds");
        assert!(why.contains("gave input 0s ago"), "{why}");
        let source = include_str!("trust.rs");
        let body = |from: &str, to: &str| {
            let start = source.find(from).expect(from);
            let rest = &source[start..];
            &rest[..rest.find(to).expect(to)]
        };
        let at = |body: &str, token: &str| body.find(token).expect(token);
        let answer = body("pub(crate) fn answer_trust(", "\nfn press(");
        assert!(at(answer, "lock_target(") < at(answer, "autotrust::prove("));
        assert!(at(answer, "autotrust::prove(") < at(answer, "viewer(seat)"));
        assert!(at(answer, "viewer(seat)") < at(answer, "autotrust::reserve("));
        let press = body("\nfn press(", "\n/// Why a human may be at the pane");
        assert!(at(press, "viewer(seat)") < at(press, "send_key("));
    }
}
