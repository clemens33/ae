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
        if matches!(
            (ask, read(seat)),
            (_, Frame::Clear) | (Ask::Trust, Frame::Account | Frame::OwnerQuestion)
        ) {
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
    if crate::store::binding::watching()
        && let Err(why) = crate::store::binding::check()
    {
        return Err(fail(seat, proof, (step, &why.to_string()), err));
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
    /// A whole account form replaced trust. Its answer needs its own proof.
    Account,
    /// A question only the owner may answer replaced trust.
    OwnerQuestion,
    /// Another prompt, or a failed capture — proof of nothing, gone included.
    Neither,
}

fn read(seat: &Seat<'_>) -> Frame {
    let Some((frame, true)) = crate::transport::capture_pane_checked(seat.server, seat.pane) else {
        return Frame::Neither;
    };
    match crate::watchdog::answer_prompt(&frame, seat.tool) {
        None => Frame::Clear,
        Some(found)
            if found.kind == crate::watchdog::DialogKind::AccountSession
                && crate::watchdog::account_form(&frame, seat.tool).is_some() =>
        {
            Frame::Account
        }
        Some(found)
            if matches!(
                found.kind,
                crate::watchdog::DialogKind::Autocompact
                    | crate::watchdog::DialogKind::BypassPermissions
                    | crate::watchdog::DialogKind::ExternalImports
            ) =>
        {
            Frame::OwnerQuestion
        }
        Some(found) => found.trust.map_or(Frame::Neither, Frame::Trust),
    }
}

/// The seat an allow-listed account-consent answer is for, and the facts the
/// move proved before it: the client names (never an account identity), the
/// conversation the move carried, and the session the start is bound to.
#[derive(Clone, Copy)]
pub(crate) struct CopySeat<'a> {
    pub(crate) dir: &'a std::path::Path,
    pub(crate) server: &'a crate::inventory::ServerId,
    /// The session's name, as the pane's seat stamps carry it.
    pub(crate) session: &'a str,
    pub(crate) pane: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) tool: &'a str,
    pub(crate) actor: &'a str,
    /// The source and target client names the allow-list matched.
    pub(crate) from: &'a str,
    pub(crate) to: &'a str,
    /// The conversation the move carried and resumed: the start must record it.
    pub(crate) conversation: &'a str,
    /// The launch generation the move minted: the start must be that one.
    pub(crate) launch: &'a str,
    /// The store row the move's successor recorded, which the target client
    /// was matched by: it must stay recorded.
    pub(crate) store: &'a str,
}

impl CopySeat<'_> {
    fn trust(&self) -> Seat<'_> {
        Seat {
            dir: self.dir,
            server: self.server,
            session: self.session,
            slot: self.slot,
            pane: self.pane,
            tool: self.tool,
        }
    }
}

/// What the allow-listed copy did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CopyAnswer {
    /// The dialog is gone and the same start opened a proven, recorded fork.
    Copied,
    /// No key was sent: the dialog holds for the human, for this reason.
    Held(String),
    /// Keys were spent and the copy is not proven; the dialog, or whatever
    /// replaced it, holds for the human.
    Failed(String),
}

/// The journal actions of the copy: the reservation, each key, the proven
/// copy and the unproven one. Each carries the start's reference.
pub(crate) const COPY_RESERVED: &str = "account-copy-reserved";
pub(crate) const COPY_KEY: &str = "account-copy-key";
pub(crate) const COPY_DONE: &str = "account-copy";
pub(crate) const COPY_FAILED: &str = "account-copy-failed";

/// Reads after the Enter that may show the idle composer.
const COPY_SETTLE_READS: usize = 4;

/// The start an answer is bound to, proven positively: the seat proof
/// [`autotrust::start`] gives (recorded server and binary, the pane stamped as
/// this slot of this session incarnation and the only pane of the slot, one
/// live tool process under it), the pane's own process and the session
/// incarnation it was proven against, the launch generation the MOVE minted,
/// the store the move's successor recorded and the conversation it carried.
/// Two bounds of one start are EQUAL; another start, even on the same
/// conversation, never inherits this move's authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    proof: Proof,
    pane_pid: u32,
    session_id: String,
}

impl Bound {
    fn episode(&self) -> &str {
        self.proof.episode()
    }
}

fn bound(seat: &CopySeat<'_>) -> Result<Bound, String> {
    if seat.conversation.is_empty() || seat.conversation == crate::launch::PENDING {
        return Err("the move carried no conversation".to_owned());
    }
    if seat.launch.is_empty() || seat.store.is_empty() {
        return Err("the move named no launch or store".to_owned());
    }
    let (meta, proof) = autotrust::start(&seat.trust())?;
    if meta.launch_id(seat.slot) != Some(seat.launch)
        || !proof
            .episode()
            .starts_with(&format!("{}:{}:", seat.slot, seat.launch))
    {
        return Err("the seat runs another launch than the move's".to_owned());
    }
    let session_id = meta.session_id().ok_or("the session has no id")?.to_owned();
    let pane_pid = crate::transport::observe_pane_probe(seat.server, seat.pane)
        .and_then(|probe| probe.pid)
        .ok_or("pane pid unreadable")?;
    let bytes = crate::meta::read_bytes(seat.dir).map_err(|why| format!("meta: {why}"))?;
    let row = |key: &str| crate::meta::first_value(&bytes, &format!("{key}.{}", seat.slot));
    if row("harness_session") != Some(seat.conversation.as_bytes()) {
        return Err("the seat records another conversation".to_owned());
    }
    if row("config_home") != Some(seat.store.as_bytes()) {
        return Err("the seat records another store".to_owned());
    }
    Ok(Bound {
        proof,
        pane_pid,
        session_id,
    })
}

/// Prove the start again: equal to `start`, or why not.
fn same_start(seat: &CopySeat<'_>, start: &Bound) -> Result<(), String> {
    match bound(seat) {
        Ok(now) if now == *start => Ok(()),
        Ok(_) => Err("the start or the conversation changed".to_owned()),
        Err(why) => Err(why),
    }
}

/// No key unless the tool's own record names the carried conversation: a copy
/// that ae could not record afterwards would lose the seat's newest work.
fn witnessed(
    seat: &CopySeat<'_>,
    start: &Bound,
    authorized: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    if !authorized(start.episode()) {
        return Err("the move no longer authorizes this account copy".to_owned());
    }
    let at = (seat.pane, seat.slot);
    crate::forkid::may_copy(seat.dir, seat.server, at, seat.conversation)
        .then_some(())
        .ok_or_else(|| "ae cannot read which conversation the tool works in".to_owned())
}

/// Reject lossy captures. Distinct login cells can otherwise compare equal.
fn copy_frame(seat: &CopySeat<'_>) -> Option<String> {
    let (frame, strict) = crate::transport::capture_screen_checked(seat.server, seat.pane)?;
    strict.then_some(frame)
}

/// Two captures `FRAME_GAP` apart, byte-equal, of the whole measured
/// account-consent form; the form. `settle` waits one gap first.
fn copy_pair(seat: &CopySeat<'_>, settle: bool) -> Result<crate::watchdog::AccountForm, String> {
    if settle {
        std::thread::sleep(FRAME_GAP);
    }
    let first = copy_frame(seat).ok_or("the pane could not be read")?;
    std::thread::sleep(FRAME_GAP);
    let second = copy_frame(seat).ok_or("the pane could not be read")?;
    if first != second {
        return Err("the account-consent dialog moved between two reads".to_owned());
    }
    crate::watchdog::account_form(&second, seat.tool)
        .ok_or_else(|| "no measured account-consent dialog is drawn".to_owned())
}

/// A pair of the SAME dialog as `form`, the whole measured block equal but for
/// the selection glyph, with option `selected` selected.
fn copy_step(
    seat: &CopySeat<'_>,
    form: &crate::watchdog::AccountForm,
    selected: usize,
    settle: bool,
) -> Result<(), String> {
    let now = copy_pair(seat, settle)?;
    if now.body != form.body || now.copy != form.copy {
        return Err("the account-consent dialog changed".to_owned());
    }
    if now.selected != selected {
        return Err("the selection is not on the expected option".to_owned());
    }
    Ok(())
}

/// Append one copy row for `seat` under the start's reference. `Err` when the
/// journal refused it.
fn copy_row(seat: &CopySeat<'_>, start: &Bound, action: &str, summary: &str) -> Result<(), String> {
    crate::store::open(seat.dir)
        .append_event(&crate::tracked::event_line(&copy_fields(
            seat,
            action,
            start.episode(),
            summary,
        )))
        .map_err(|why| why.to_string())
}

fn copy_fields<'a>(
    seat: &'a CopySeat<'a>,
    action: &'a str,
    reference: &'a str,
    summary: &'a str,
) -> crate::tracked::EventFields<'a> {
    crate::tracked::EventFields {
        ts: crate::time::Timestamp::now(),
        actor: seat.actor,
        action,
        target: seat.agent,
        reference,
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
/// journal's lock from the journal read strictly ([`autotrust::ledger`]), so a
/// second attempt on the same start finds the first and sends nothing, then
/// read back strictly to exactly one committed reservation. Any doubt holds.
fn reserve_copy(seat: &CopySeat<'_>, start: &Bound) -> Result<(), String> {
    let reference = start.episode();
    let mine = |events: &[crate::events::Event]| {
        events
            .iter()
            .filter(|event| {
                event.action == COPY_RESERVED && event.reference.as_deref() == Some(reference)
            })
            .count()
    };
    let summary = format!("{} -> {}", seat.from, seat.to);
    let line = crate::tracked::event_line(&copy_fields(seat, COPY_RESERVED, reference, &summary));
    let store = crate::store::open(seat.dir);
    match store.append_event_decided(|source| {
        let events = autotrust::ledger(source)?;
        if mine(&events) == 0 {
            Ok(line)
        } else {
            Err("this start already spent its answer".to_owned())
        }
    }) {
        Err(why) => return Err(format!("the reservation was not written ({why})")),
        Ok(Err(why)) => return Err(why),
        Ok(Ok(())) => {}
    }
    let events = autotrust::ledger(store.events_source().complete())?;
    if mine(&events) == 1 {
        Ok(())
    } else {
        Err("the reservation did not read back exactly once".to_owned())
    }
}

/// Answer the measured account-consent dialog on `seat` with its copy option:
/// the start proven and bound to the carried conversation, two equal reads of
/// the whole measured form, no client input, the start proven unchanged, a
/// durable reservation read back, then Down to the copy option only (on the
/// first form never Up, never a digit), each key preceded by the start's proof
/// and followed by two equal reads of the same form with the next option
/// selected, and Enter. A second question that copies to the same login and
/// selects Go Back gets one Up, two equal reads on Continue and Enter. Last,
/// two equal reads of an idle composer or a measured trust block, and proof
/// that the same start opened a fork of the carried conversation. Every key is
/// journaled before the next; anything unproven after the reservation fails
/// closed and the dialog holds for the human.
pub(crate) fn answer_copy(seat: &CopySeat<'_>, authorized: &dyn Fn(&str) -> bool) -> CopyAnswer {
    let Some(_held) = super::lock_target(seat.dir, seat.pane, Duration::ZERO) else {
        return CopyAnswer::Held("another delivery holds the pane".to_owned());
    };
    let start = match bound(seat) {
        Ok(start) => start,
        Err(why) => return CopyAnswer::Held(why),
    };
    let form = match copy_pair(seat, false) {
        Ok(form) => form,
        Err(why) => return CopyAnswer::Held(why),
    };
    // A selection past the copy rests on the lasting "don't ask again"
    // choice. ae moves Down toward the copy only and never wraps around, so
    // the human answers, before any reservation or key.
    if form.selected > form.copy {
        return CopyAnswer::Held(
            "the dialog selects the lasting \"don't ask again\" choice".to_owned(),
        );
    }
    if let Some(why) = held(super::recently_viewed(seat.server, seat.pane)) {
        return CopyAnswer::Held(why);
    }
    if let Err(why) = witnessed(seat, &start, authorized)
        .and_then(|()| same_start(seat, &start))
        .and_then(|()| reserve_copy(seat, &start))
    {
        return CopyAnswer::Held(why);
    }
    let failed = |why: &str| {
        let _ = copy_row(seat, &start, COPY_FAILED, why);
        CopyAnswer::Failed(why.to_owned())
    };
    let press = |key| copy_key(seat, &start, key, authorized);
    for next in form.selected + 1..=form.copy {
        if let Err(why) = press(Key::Down).and_then(|()| copy_step(seat, &form, next, true)) {
            return failed(&why);
        }
    }
    // The copy option's own pair, re-read even when no Down was owed.
    if let Err(why) = copy_step(seat, &form, form.copy, false) {
        return failed(&why);
    }
    if let Err(why) = press(Key::Enter) {
        return failed(&why);
    }
    // A tool may ask a second question before it copies (2.1.358): answered
    // once, whole and proven, inside the same settle reads.
    let mut confirmed = false;
    let mut gap = "no idle composer followed the Enter";
    for _ in 0..COPY_SETTLE_READS {
        let Some(frame) = steady_frame(seat) else {
            continue;
        };
        if copy_ready(&frame, seat.tool) {
            let at = (seat.pane, seat.slot);
            let opened = crate::forkid::opened_in(seat.dir, seat.server, at, seat.conversation);
            let crate::forkid::Opened::Copied(id) = opened else {
                gap = "after the Enter: ae could not record which conversation it opened";
                continue;
            };
            let now = CopySeat {
                conversation: &id,
                ..*seat
            };
            if let Err(why) = same_start(&now, &start) {
                let why = format!("the copy is recorded as {id}, keep it; {why}");
                return failed(&format!("after the Enter: {why}"));
            }
            let summary = format!("{} -> {}: copy and continue as {id}", seat.from, seat.to);
            return match copy_row(seat, &start, COPY_DONE, &summary) {
                Ok(()) => CopyAnswer::Copied,
                Err(why) => failed(&format!("the copy was not journaled ({why})")),
            };
        }
        if confirmed {
            continue;
        }
        if let Some(question) = crate::watchdog::copy_confirm(&frame, seat.tool) {
            if let Err(why) = answer_confirm(seat, &form, &question, press) {
                return failed(&format!("at the second question: {why}"));
            }
            confirmed = true;
        }
    }
    failed(gap)
}

/// The copy's second question, answered only as measured: it names the same
/// login as the first form and selects `Go Back`; one Up, then two equal reads
/// of the same block with `Continue` selected, then Enter. Anything else sends
/// no further key.
fn answer_confirm(
    seat: &CopySeat<'_>,
    form: &crate::watchdog::AccountForm,
    question: &crate::watchdog::CopyConfirm,
    press: impl Fn(Key) -> Result<(), String>,
) -> Result<(), String> {
    if question.login != form.login {
        return Err("it names another login".to_owned());
    }
    if question.selected != 1 {
        return Err("it does not select Go Back".to_owned());
    }
    press(Key::Up)?;
    let now = steady_frame(seat)
        .and_then(|frame| crate::watchdog::copy_confirm(&frame, seat.tool))
        .ok_or("no steady measured second question is drawn")?;
    if now.body != question.body || now.login != question.login {
        return Err("the second question changed".to_owned());
    }
    if now.selected != 0 {
        return Err("the selection is not on Continue".to_owned());
    }
    press(Key::Enter)
}

/// Prove the start unchanged, re-check client input, press `key`, and journal
/// it before anything else.
fn copy_key(
    seat: &CopySeat<'_>,
    start: &Bound,
    key: Key,
    authorized: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    witnessed(seat, start, authorized).or_else(|why| same_start(seat, start).and(Err(why)))?;
    same_start(seat, start)?;
    if let Some(why) = held(super::recently_viewed(seat.server, seat.pane)) {
        return Err(why);
    }
    let name = match key {
        Key::Enter => "Enter",
        Key::Up => "Up",
        _ => "Down",
    };
    let pressed = crate::transport::send_key(seat.server, seat.pane, key);
    let word = if pressed { "sent" } else { "refused" };
    copy_row(seat, start, COPY_KEY, &format!("{name} {word}"))?;
    if pressed {
        Ok(())
    } else {
        Err(format!("tmux refused {name}"))
    }
}

/// A whole trust block may follow the copy before the composer appears.
/// Either frame still needs the independent fork proof. Trust itself is
/// answered only by the normal trust path on a subsequent observation.
fn copy_ready(frame: &str, agent_bin: &str) -> bool {
    if let Some(prompt) = crate::watchdog::answer_prompt(frame, agent_bin) {
        return prompt.trust.is_some();
    }
    crate::harness_state::classify(frame, crate::tool::ToolKind::from_binary_name(agent_bin))
        == crate::harness_state::HarnessState::Idle
}

/// Two equal reads `FRAME_GAP` apart, each after a gap; the frame, or `None`
/// when a read fails or the two differ.
fn steady_frame(seat: &CopySeat<'_>) -> Option<String> {
    let read = || {
        std::thread::sleep(FRAME_GAP);
        copy_frame(seat)
    };
    let first = read()?;
    let second = read()?;
    (first == second).then_some(second)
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

    /// A move that carried no conversation, or named no launch or no store,
    /// binds no start: each refusal is its own, given before the seat is read.
    #[test]
    fn a_move_without_conversation_launch_or_store_binds_no_start() {
        let dir = std::path::Path::new("/nonexistent/ae-consent2354-bound");
        let server = crate::inventory::ServerId::Ambient;
        let refusal = |conversation: &str, launch: &str, store: &str| {
            let seat = super::CopySeat {
                dir,
                server: &server,
                session: "s",
                pane: "%0",
                agent: "lead",
                slot: "main",
                tool: "claude",
                actor: "watchdog",
                from: "claude",
                to: "claude-work",
                conversation,
                launch,
                store,
            };
            super::bound(&seat).expect_err("no start is bound")
        };
        let pending = crate::launch::PENDING;
        assert_eq!(refusal("", "g1", "/s"), "the move carried no conversation");
        assert_eq!(
            refusal(pending, "g1", "/s"),
            "the move carried no conversation"
        );
        assert_eq!(refusal("c1", "", "/s"), "the move named no launch or store");
        assert_eq!(refusal("c1", "g1", ""), "the move named no launch or store");
        assert_ne!(
            refusal("c1", "g1", "/s"),
            "the move named no launch or store"
        );
    }

    /// Every copy row and the reservation carry the start's own reference:
    /// only a reservation of that same start spends it, and neither a key row
    /// of the start nor another start's reservation does.
    #[test]
    fn copy_rows_and_the_reservation_carry_the_start_reference() {
        let dir = std::path::PathBuf::from(format!(
            "/tmp/ae-trust-copy-reference-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let server = crate::inventory::ServerId::Ambient;
        let seat = super::CopySeat {
            dir: &dir,
            server: &server,
            session: "s",
            pane: "%0",
            agent: "lead",
            slot: "main",
            tool: "claude",
            actor: "watchdog",
            from: "claude",
            to: "claude-work",
            conversation: "c1",
            launch: "g1",
            store: "/s",
        };
        let bound = |episode: &str| super::Bound {
            proof: crate::autotrust::Proof::sample(episode),
            pane_pid: 1,
            session_id: "u-1".to_owned(),
        };
        let (start, other) = (bound("main:g1:7"), bound("main:g0:6"));
        assert_eq!(start.episode(), "main:g1:7");
        super::copy_row(&seat, &start, super::COPY_KEY, "Down sent").expect("key row");
        assert_eq!(super::reserve_copy(&seat, &other), Ok(()));
        assert_eq!(super::reserve_copy(&seat, &start), Ok(()));
        assert_eq!(
            super::reserve_copy(&seat, &start),
            Err("this start already spent its answer".to_owned())
        );
        let source = crate::store::open(&dir).events_source().complete();
        let events = crate::autotrust::ledger(source).expect("journal");
        let rows: Vec<_> = events
            .iter()
            .map(|event| (event.action.as_str(), event.reference.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (super::COPY_KEY, Some("main:g1:7")),
                (super::COPY_RESERVED, Some("main:g0:6")),
                (super::COPY_RESERVED, Some("main:g1:7")),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
