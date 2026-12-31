//! Seat start and readiness: the pane command, the wait for the agent, the gated launch-turn delivery.

use super::{
    FORK_POLLS, LAUNCH_FAILED_ACTION, LAUNCH_READY_POLLS, Launching, Path, READY_CHUNK,
    READY_CHUNKS, START_POLL, START_POLLS, ServerId, Session, ToolKind, Write, config, deliver, io,
    launch, meta, transport, write_private,
};
use crate::policy::files::{OnDisk, proved_start, read_proof};

/// Phase 1 of a seat launch: hand one agent's pane the command that BECOMES
/// its agent, and wait for the tool to take the pane over.
///
/// Pastes the pane command, waits for the tool's process, and stamps
/// `launch_time`. The gated launch turn is NOT delivered here — it is
/// returned, so the caller delivers it after the monitors start. The paste
/// gate is evaluated at this exec-time moment for the reason the caller
/// states.
pub(super) fn start_agent(
    shape: &Session,
    dir: &Path,
    core: &Path,
    agent: &Launching,
    server: &ServerId,
    setup: bool,
    err: &mut impl Write,
) -> io::Result<Result<Option<LaunchTurn>, String>> {
    // THE MARKER IS THE CREATE-VS-RESUME DISCRIMINATOR, so a fresh seat must
    // not inherit one.
    if !shape.resuming
        && let Err(why) = crate::run::clear_slot(dir, &agent.slot)
    {
        writeln!(
            err,
            "ae: could not clear the start marker for '{}' ({why}) — agent not started",
            agent.slot
        )?;
        return Ok(Err(format!("stale start marker for {}", agent.slot)));
    }
    let resuming_seat =
        crate::lifecycle::path_exists(&crate::run::started_marker(dir, &agent.slot));
    let before = held(dir, &agent.slot);
    // Fire and forget: the reader here IS a shell, and an unconfirmed submit
    // must not abort a launch that may well have taken.
    // One head for line and wait: a link moving between two reads cannot disagree.
    let head = crate::run::pane_head(core);
    let snapshot = agent
        .command_snapshot
        .as_ref()
        .map(config::ResolvedCommand::as_str);
    let mut command = crate::run::pane_line(&head, dir, &agent.slot, snapshot);
    if setup {
        command.push_str(" --picked");
    }
    // tmux can open the pane in the home directory when chdir fails.
    let command = match &agent.resume_folder {
        Some(folder) => format!("cd {} && {command}", launch::shell_quote(folder)),
        None => command,
    };
    let _ = deliver::submit_shell_text(server, &agent.pane, &command);
    let launched = head
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    wait_for_agent_start(server, &agent.pane, agent.tool, &launched);
    if agent.tool.adapter().capture.is_needed() {
        // Kept as the legacy/lifecycle launch stamp. Capture safety uses the
        // separate `capture_floor` already published before this exec.
        let _ = meta::rewrite(
            dir,
            &format!("launch_time.{}", agent.slot),
            Some(&crate::time::Timestamp::now().epoch().to_string()),
        );
    }
    let proves = resuming_seat && agent.tool.proves_instructions();
    // `_run` may still await `--version` (3 s at most); the turn reads the proof it records next.
    for _ in 0..u32::from(proves) * 40 {
        match transport::observe_pane_probe(server, &agent.pane) {
            Some(now) if now.command == launched => std::thread::sleep(START_POLL),
            _ => break,
        }
    }
    let seat = (&*shape.name, &*agent.slot, &*agent.name);
    let resumed = proves.then(|| LaunchTurn::resumed(dir, seat, agent.tool, &before));
    Ok(Ok(resumed.flatten()))
}

/// The proof's start and the recorded id of a seat, read before the pane command of a start.
pub(crate) fn held(dir: &Path, slot: &str) -> (Option<String>, String) {
    let bytes = meta::read_bytes(dir).unwrap_or_default();
    let id = crate::lifecycle::meta_value(&bytes, &format!("harness_session.{slot}"));
    (proved_start(dir, slot), id)
}

/// The launch, render fingerprint and start of an instructions claim.
type Claim = (String, String, String);

/// The text of a launch turn, with the claim of the update that it carries.
pub(crate) struct LaunchTurn {
    pub(crate) text: String,
    claim: Option<Claim>,
}

impl LaunchTurn {
    /// The turn of a resumed seat. An exact resume, where the proof names a new start of the
    /// recorded id, gets one turn for what ae owes it or none. Every doubt keeps the turn of
    /// [`launch::resume_prompt`].
    pub(crate) fn resumed(
        dir: &Path,
        (session, slot, agent): (&str, &str, &str),
        tool: ToolKind,
        (start, id): &(Option<String>, String),
    ) -> Option<Self> {
        // The claim is bound to the start of the proof that qualifies this resume.
        let proven = match read_proof(dir, slot) {
            OnDisk::Proof(proof) if proof.binding.conversation == *id => Some(proof.binding.start),
            _ => None,
        };
        let proven = proven.filter(|now| launch::id_probeable(id) && Some(now) != start.as_ref());
        let Some(proven) = proven else {
            let text = launch::resume_prompt(tool, dir, slot, agent);
            return (!text.is_empty()).then_some(Self { text, claim: None });
        };
        let asks = launch::request_block(dir, slot, agent);
        // A row that this start did not move to the render is owed: Codex takes no new
        // instructions on a resume, and `_run` kept or dropped a Claude row for the same reason.
        let (body, claim) = claim_update(dir, session, slot, &proven).unzip();
        // Nothing owed: no turn.
        asks.as_ref().or(body.as_ref())?;
        let head = Some(format!(
            "ae: this conversation was resumed. You are agent {agent} (slot {slot}) of session {session}, and the helpers in {}/ are your own.",
            dir.display()
        ));
        let said = [head, asks, cut(dir, session, slot)];
        let said = said.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let text = said + body.as_deref().unwrap_or_default();
        let text = crate::provenance::first_line(&crate::provenance::ctx(), &text);
        Some(Self { text, claim })
    }

    /// The stamp moves only after a proven submit, and a turn that never landed releases its claim.
    pub(crate) fn settle(self, dir: &Path, slot: &str, outcome: TurnOutcome) {
        let Some((launch, wanted, start)) = self.claim else {
            return;
        };
        // A refused Codex turn can have been pasted: the exposure stays, only the claim goes.
        if matches!(outcome, TurnOutcome::Undelivered | TurnOutcome::Blocked) {
            let _ = meta::release_instructions(dir, slot, &launch, &wanted);
        } else {
            let (to, sent) = ((slot, launch.as_str()), outcome == TurnOutcome::Submitted);
            let _ = meta::settle_pasted(dir, to, &wanted, Some(&start), sent);
        }
    }
}

/// The update that the exact resume of `slot` is owed, claimed: its text and its claim.
fn claim_update(dir: &Path, session: &str, slot: &str, proven: &str) -> Option<(String, Claim)> {
    // The charter step of the orchestrator seat owns its instructions. A short
    // notice is worth the wait only where a watchdog will send it.
    if crate::run::instructions::is_charter_seat(dir, slot)
        || (crate::session_launch::watchdog_enabled_for_session(dir)
            && crate::session_notice::holds_update(dir, session, slot))
    {
        return None;
    }
    let (render, _) = crate::run::current_context(dir, slot).ok()?;
    let wanted = crate::run::instructions_fingerprint(&render);
    let launch = recorded_launch(dir, slot)?;
    let attempt = crate::watchdog_daemon::attempt_id();
    // The proof names the render before the paste, so a lost settlement never reads current.
    meta::claim_exposed(dir, (slot, &launch), &wanted, (&attempt, Some(proven)))
        .ok()
        .filter(|taken| *taken)?;
    let head = crate::watchdog_daemon::update_head("");
    Some((
        format!("\n\n{head}\n\n{render}"),
        (launch, wanted, proven.to_owned()),
    ))
}

/// The sentence for a turn that a stop cut and nothing followed.
fn cut(dir: &Path, session: &str, slot: &str) -> Option<String> {
    let bytes = meta::read_bytes(dir).unwrap_or_default();
    let meta = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let row = meta.roster().iter().find(|row| row.slot == slot)?;
    let events = crate::session::SessionRead::open(dir).ok()?.events;
    let home = crate::doors::home();
    crate::board::open_cut(&events, (session, dir), row, (home.as_deref(), i64::MAX))?;
    Some("Your last turn was cut: check what its command already did before you go on.".to_owned())
}

/// The launch ID this seat launches with: the one it already has, else a fresh
/// one. It has two jobs: disambiguating post-launch capture in a tool's own
/// store, and guarding observed-model writes against a re-created seat.
///
/// Every tool needs the second job. The first and marker injection remain
/// gated by the adapter's capture and marker capabilities. Measured 2026-09-04:
/// two codex seats resumed while both were still `pending` then raced onto ONE
/// rollout and recorded the SAME id twice.
pub(crate) fn launch_token(_tool: ToolKind, stored: Option<String>) -> String {
    stored
        .filter(|id| !id.is_empty())
        .unwrap_or_else(launch::generate_uuid)
}

/// Must this seat's first turn be PASTED rather than baked into its argv?
///
/// `_run` appends the inline first message on the CREATE path alone; EVERY
/// resume composes with an empty prompt — the exact one, and equally the fresh
/// fallback a seat whose recorded id fails its store probe has to take. So the start
/// marker decides this, and the id must not: a codex seat resumed while its
/// `harness_session` is still `pending` takes that fallback, and gating on a
/// probeable id would leave it with NO user turn at all. It would then write no
/// rollout (see `launch::initial_prompt_for` for the measurement), so the
/// re-capture that `launching_capture` deliberately schedules for exactly those
/// pending slots would find nothing, and the seat would stay unresumable for
/// the rest of its life.
pub(crate) const fn launch_turn_is_pasted(tool: ToolKind, resuming_seat: bool) -> bool {
    resuming_seat && tool.adapter().input.paste_initial_on_resume
}

/// What one seat's launch turn DID — the fact a per-slot caller needs and the
/// roster-wide launch deliberately ignores.
///
/// A launch delivers N turns and fails none of them loudly enough to stop:
/// each failure is already durable on its own (the preserved file, the event,
/// the stderr line). A SINGLE-slot caller answers for one seat and must map
/// the turn onto its own exit code, so the same delivery reports what it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnOutcome {
    /// The turn was pasted and its submit PROVEN.
    Submitted,
    /// The turn was pasted and Enter pressed, but the submit could not be
    /// proven or the Codex model footer never appeared.
    Unconfirmed,
    /// The turn never landed. The text is preserved and the failure recorded.
    Undelivered,
    /// The turn never landed because the seat shows a prompt only the HUMAN
    /// may answer, named in the recorded failure; the text is preserved.
    Blocked,
    /// The seat lost its proof of life. Inspect the pane before taking action.
    Stopped,
}

/// What a launch turn does when its seat shows a prompt only the human may
/// answer — the CALLER's choice, because only the caller knows whether a human
/// is there to answer it. A pasted Codex turn always gives a question
/// the same deadline as its model footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnHumanPrompt {
    /// Keep the whole readiness wait: a human at a fresh launch answers the
    /// prompt, and the turn must still land by itself.
    Wait,
    /// Give the pane back once the SAME prompt holds on two consecutive reads:
    /// a single-seat verb's caller is often an agent, which cannot answer it
    /// and needs control back to tell the human.
    FailFast,
}

/// One readiness chunk: the input became ready, or it did not and the pane
/// showed this human-only prompt, if any.
pub(super) enum ReadyRead {
    Ready,
    Unready(Option<crate::watchdog::HumanPrompt>),
}

/// Where the launch turn's readiness wait ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Readiness {
    Ready,
    Blocked(crate::watchdog::HumanPrompt),
    NotReady,
}

/// Fold the readiness chunks, in order, into where the wait ends — pure, so
/// the caller's choice is pinnable without a pane. A prompt is STABLE when the
/// same question held on two consecutive reads, never one, and readiness wins
/// the moment it comes, a prompt the human answered included. `FailFast` stops
/// at the first stable prompt; `Wait` reads every chunk and names the prompt
/// only when it is still stable at the end.
pub(super) fn settle(reads: impl IntoIterator<Item = ReadyRead>, on: OnHumanPrompt) -> Readiness {
    let mut previous: Option<crate::watchdog::HumanPrompt> = None;
    let mut stable = None;
    for read in reads {
        let ReadyRead::Unready(current) = read else {
            return Readiness::Ready;
        };
        stable = match (previous.take(), &current) {
            (Some(before), Some(now)) if before.question == now.question => Some(now.clone()),
            _ => None,
        };
        if on == OnHumanPrompt::FailFast
            && let Some(prompt) = &stable
        {
            return Readiness::Blocked(prompt.clone());
        }
        previous = current;
    }
    stable.map_or(Readiness::NotReady, Readiness::Blocked)
}

/// How many polls one chunk takes to wait `READY_CHUNK` poll intervals, for
/// either input model. A modelled wait sleeps once per poll; an unmodelled one
/// spends its first poll on the capture it compares against
/// (`deliver::wait_input_ready`), so its chunk takes one poll more to wait as
/// long, and the chunked wait keeps the whole launch budget for both.
pub(super) const fn chunk_polls(model: crate::tool::InputModel) -> u32 {
    if model.is_modelled() {
        READY_CHUNK
    } else {
        READY_CHUNK + 1
    }
}

/// The launch turn's readiness wait. A tool whose adapter row names a
/// human-only prompt is waited on in chunks, its pane read for that prompt
/// between them through the same capture door readiness uses; every other
/// tool waits exactly as before, in one piece. A measured trust block between
/// chunks is handed to `trusted`, and one it answered reads as no prompt, so
/// the wait goes on toward a ready box.
fn wait_ready(
    server: &ServerId,
    pane: &str,
    (tool, gate): (ToolKind, deliver::VoiceGate),
    on: OnHumanPrompt,
    mut trusted: impl FnMut() -> bool,
) -> Readiness {
    let input = tool.adapter().input;
    let polled =
        |polls| deliver::wait_input_ready(server, pane, (input.model, input.composed), gate, polls);
    if !deliver::prompt_row(Some(tool)) {
        return if polled(LAUNCH_READY_POLLS) {
            Readiness::Ready
        } else {
            Readiness::NotReady
        };
    }
    let reads = (0..READY_CHUNKS).map(|_| {
        if polled(chunk_polls(input.model)) {
            return ReadyRead::Ready;
        }
        let prompt = super::launch_human_prompt(server, pane, tool);
        if prompt.as_ref().is_some_and(|asked| asked.trust.is_some()) && trusted() {
            return ReadyRead::Unready(None);
        }
        ReadyRead::Unready(prompt)
    });
    settle(reads, on)
}

/// The seat's `launch_id.<slot>`, read through the classified no-follow door:
/// `None` when the record names none or cannot be read.
pub(super) fn recorded_launch(dir: &Path, slot: &str) -> Option<String> {
    match crate::store::read_capped_in(dir, crate::store::META, u64::MAX) {
        Ok(crate::store::SourceRead::Ready(bytes)) => {
            meta::Meta::parse(&String::from_utf8_lossy(&bytes))
                .launch_id(slot)
                .map(str::to_owned)
        }
        _ => None,
    }
}

fn same_seat(dir: &Path, server: &ServerId, pane: &str, slot: &str, token: Option<&str>) -> bool {
    if recorded_launch(dir, slot).as_deref() != token {
        return false;
    }
    let live = deliver::observe_pane_liveness(server, dir, pane, slot);
    deliver::late_refusal(deliver::Shape::Launch, live).is_none()
}

fn stopped(stage: deliver::Stage) -> (TurnOutcome, String) {
    let risk = match stage {
        deliver::Stage::BeforeInput => "",
        _ => " A shell may hold or have run part of the text. Do not press Enter there.",
    };
    let clause = stage.clause();
    let why = format!("cannot confirm the same live agent — {clause}.{risk} Inspect the pane.");
    (TurnOutcome::Stopped, why)
}

/// The re-proof a launch turn makes under the pane's send lock: the seat still
/// carries the launch token it carried before the readiness wait (the lock
/// wait can cross a replacement start in the same pane), it is a live agent,
/// not a shell, and its input is ready now, the recording gate read on the
/// same capture. [`READY_CHUNK`] polls: a delivery that just released the lock
/// has verified its own submit, so the box is clear or about to be.
fn ready_under_lock(
    dir: &Path,
    (server, pane): (&ServerId, &str),
    (slot, token): (&str, Option<&str>),
    (tool, gate): (ToolKind, deliver::VoiceGate),
) -> bool {
    let input = tool.adapter().input;
    same_seat(dir, server, pane, slot, token)
        && deliver::wait_input_ready(
            server,
            pane,
            (input.model, input.composed),
            gate,
            READY_CHUNK,
        )
}

/// The launch turn's effects, run under the pane's send lock: the recording
/// gate read from the record NOW (the readiness wait leaves the lock free, so
/// a replacement start in the same pane can change the voice proof under a
/// gate read before it), the re-proof, the paste and the proven submit. `Err`
/// is the reason.
fn turn_under_lock(
    dir: &Path,
    (server, pane): (&ServerId, &str),
    (slot, token): (&str, Option<&str>),
    tool: ToolKind,
    prompt: &str,
) -> Result<TurnOutcome, (TurnOutcome, String)> {
    use deliver::{NotStaged, Stage, StageFailure, SubmitState};

    let failed = |why| (TurnOutcome::Undelivered, why);
    let gate = deliver::VoiceGate::of(dir, slot, Some(tool));
    deliver::receipt::mark(dir, pane).map_err(|why| {
        failed(format!(
            "the pane's paste mark cannot be replaced ({why}); nothing was pasted"
        ))
    })?;
    let current = || same_seat(dir, server, pane, slot, token);
    if !ready_under_lock(dir, (server, pane), (slot, token), (tool, gate)) {
        if !current() {
            return Err(stopped(Stage::BeforeInput));
        }
        return Err(failed(
            "the seat is no longer ready. Nothing was pasted".to_owned(),
        ));
    }
    // NO select-pane: `paste-buffer -t` writes to the NAMED pane, and
    // selecting mid-send routes the human's in-flight keystrokes into the
    // target — acute under lead-pair, where two agents share window 0.
    // The composer model too: a question drawn after the re-proof gets no byte.
    let look = || {
        deliver::stage_into_empty(
            server,
            (&deliver::first_turn::buffer_name(slot), prompt.as_bytes()),
            pane,
            (gate, tool.input_model(), None),
            None,
            || (!current()).then_some(()),
        )
    };
    let mut staged = look();
    // A redraw passes and a question stays: prove the box and look once more.
    if matches!(&staged, Err(NotStaged::Failure(StageFailure::Occupied(_)))) {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if ready_under_lock(dir, (server, pane), (slot, token), (tool, gate)) {
            staged = look();
        }
    }
    staged.map_err(|why| match why {
        NotStaged::Failure(StageFailure::Occupied(held)) if current() => {
            failed(format!("{} — nothing was pasted", held.describe()))
        }
        // A dead seat draws no box either: it is the stop that counts.
        NotStaged::Gone(()) | NotStaged::Failure(StageFailure::Occupied(_)) => {
            stopped(Stage::BeforeInput)
        }
        NotStaged::Failure(StageFailure::Held(state)) => failed(format!(
            "{} — nothing was pasted",
            deliver::DeferHeld::of_voice(state).describe()
        )),
        NotStaged::Failure(failure) => failed(format!(
            "submit UNCONFIRMED ({failure:?}) — it may be staged unsent"
        )),
    })?;
    let mut held = None;
    let result = deliver::submit_staged_with(
        server,
        pane,
        (tool.input_model(), gate),
        deliver::Policy::DIRECT,
        |_, frame| {
            held = gate.enter_hold(frame);
            held.is_none() && current()
        },
    );
    match (result, held) {
        (Err(stage), Some(why)) if current() => Err(failed(format!(
            "submit UNCONFIRMED — {why}. {}",
            stage.clause()
        ))),
        (Err(stage), _) => Err(stopped(stage)),
        (Ok(_), _) if !current() => Err(stopped(Stage::Entered)),
        (Ok(SubmitState::Submitted), _) => Ok(TurnOutcome::Submitted),
        (Ok(SubmitState::Unknown(_)), _) => Ok(TurnOutcome::Unconfirmed),
        (Ok(SubmitState::StillStaged), _) => Err(failed(
            "submit UNCONFIRMED — the turn is staged unsent in the input box".to_owned(),
        )),
    }
}

fn blocked_reason(asked: &crate::watchdog::HumanPrompt) -> String {
    let mut reason = format!(
        "a prompt only the human may answer is up: \"{}\" — press: {}",
        asked.question, asked.keys
    );
    if let Some(notice) = asked.startup_notice() {
        reason.push_str(" — ");
        reason.push_str(&notice);
    }
    crate::board::terminal_text(&reason)
}

/// A Codex launch gives the footer and a human question the same 30 s,
/// including for a single-seat caller. `attempt` has released the send
/// lock before `trusted` can try to acquire it.
fn codex_turn(
    dir: &Path,
    (server, pane): (&ServerId, &str),
    (slot, token): (&str, Option<&str>),
    tool: ToolKind,
    prompt: &str,
    mut trusted: impl FnMut() -> bool,
    ended: impl Fn() -> bool,
) -> Result<(), (TurnOutcome, String)> {
    use deliver::first_turn::{Hold, Turn};
    use deliver::{SubmitState, Unverifiable};

    let mut turn = Turn::new(server, pane, tool, prompt);
    loop {
        // A final read at the deadline must still allow the footerless paste.
        let last = turn.remaining().is_zero();
        let current = || same_seat(dir, server, pane, slot, token);
        let result = turn.attempt(dir, slot, current);
        // A failed seed tells its owner to send it again. Once an Enter
        // may have landed, report doubt instead, even across a question.
        let failure = |outcome, why: String| match turn.stage {
            deliver::Stage::BeforeInput => Err((outcome, why)),
            deliver::Stage::Pasted => Err((
                outcome,
                format!(
                    "{why} — the paste may still be in the box unsent. Check it before sending again"
                ),
            )),
            deliver::Stage::Entered => {
                Err((TurnOutcome::Unconfirmed, format!("after Enter, {why}")))
            }
        };
        match result {
            Err(Hold::Gone) => return Err(stopped(turn.stage)),
            Err(Hold::Waiting | Hold::Question(_)) if ended() => {
                return failure(
                    TurnOutcome::Undelivered,
                    "the tool ended at its start".to_owned(),
                );
            }
            Err(Hold::Question(asked)) => {
                if last {
                    return failure(TurnOutcome::Blocked, blocked_reason(&asked));
                }
                if asked.trust.is_some() && trusted() {
                    continue;
                }
            }
            Err(Hold::Waiting) if last => {
                return failure(
                    TurnOutcome::Undelivered,
                    "no ready input box within 30s".to_owned(),
                );
            }
            Err(Hold::Waiting) => {}
            Err(Hold::Failed(why)) => return failure(TurnOutcome::Undelivered, why),
            Ok(state) => {
                let why = match state {
                    _ if turn.missing_footer => "the model footer did not appear within 30s",
                    SubmitState::Submitted => return Ok(()),
                    SubmitState::StillStaged => "the input box did not clear after Enter",
                    SubmitState::Unknown(Unverifiable::CaptureUnreadable) => {
                        "the last screen could not be read"
                    }
                    SubmitState::Unknown(_) => "the last screen showed no readable input box",
                };
                return Err((TurnOutcome::Unconfirmed, why.to_owned()));
            }
        }
        turn.pause();
    }
}

/// The gated, loud, DURABLE launch-turn delivery, for ONE seat.
///
/// The side effects are unchanged and unconditional: a failure preserves the
/// text, records the event and says so on stderr. The RETURN is the addition —
/// the launch throws it away, a single-slot caller reads it.
#[expect(
    clippy::too_many_arguments,
    reason = "one seat's delivery facts plus the caller's prompt choice, spelled out"
)]
pub(crate) fn deliver_launch_turn(
    dir: &Path,
    server: &ServerId,
    slot: &str,
    pane: &str,
    tool: ToolKind,
    prompt: &str,
    on_prompt: OnHumanPrompt,
    err: &mut impl Write,
) -> io::Result<TurnOutcome> {
    let mut tried = crate::autotrust::InWait::Again;
    launch_turn(
        (dir, server),
        (slot, pane),
        tool,
        prompt,
        (on_prompt, None),
        &mut tried,
        err,
    )
    .map(|(outcome, _)| outcome)
}

/// Return the delivery warning separately from any trust notes on stderr.
/// A restore waits for the final liveness check before showing it again.
pub(super) fn launch_turn(
    (dir, server): (&Path, &ServerId),
    (slot, pane): (&str, &str),
    tool: ToolKind,
    prompt: &str,
    (on_prompt, startup): (OnHumanPrompt, Option<super::Startup>),
    tried: &mut crate::autotrust::InWait,
    err: &mut impl Write,
) -> io::Result<(TurnOutcome, Option<String>)> {
    let ended = || startup.is_some_and(|start| start.ended(dir, server, pane, slot, tool));
    let trusted = || {
        if *tried == crate::autotrust::InWait::Again {
            *tried = crate::autotrust::in_wait(dir, server, slot, pane, &mut *err);
            return *tried == crate::autotrust::InWait::Trusted;
        }
        false
    };
    let token = recorded_launch(dir, slot);
    let target = (server, pane);
    let seat = (slot, token.as_deref());
    let (outcome, reason) = if tool.input_model() == crate::tool::InputModel::StyleDelimited {
        let Err(report) = codex_turn(dir, target, seat, tool, prompt, trusted, ended) else {
            return Ok((TurnOutcome::Submitted, None));
        };
        report
    } else {
        let gate = deliver::VoiceGate::of(dir, slot, Some(tool));
        match wait_ready(server, pane, (tool, gate), on_prompt, trusted) {
            // Take the send lock only after readiness, so the trust answer can
            // acquire it. Re-prove the seat under it and hold it through Enter.
            Readiness::Ready => match deliver::launch_lock(dir, pane) {
                None => (
                    TurnOutcome::Undelivered,
                    "another delivery held the target lock; nothing was pasted".to_owned(),
                ),
                Some(_send) => match turn_under_lock(dir, target, seat, tool, prompt) {
                    Ok(turn) => return Ok((turn, None)),
                    Err(report) => report,
                },
            },
            Readiness::Blocked(asked) => (TurnOutcome::Blocked, blocked_reason(&asked)),
            Readiness::NotReady => (
                TurnOutcome::Undelivered,
                "input never reached a confirmed-ready state within 45s (still initializing, busy, modal, or unreadable)".to_owned(),
            ),
        }
    };
    let file = dir.join(format!("undelivered.launch-{slot}.txt"));
    let preserved = write_private(&file, prompt).is_ok();
    let mut warning = if outcome == TurnOutcome::Unconfirmed {
        format!("ae: launch turn unconfirmed for {slot} (pane {pane}): {reason}")
    } else {
        record_failure(dir, slot, pane, tool, &reason);
        format!("ae: LAUNCH PROMPT NOT DELIVERED to {slot} (pane {pane}): {reason}")
    };
    if preserved {
        warning.push_str("\nae: the text is preserved at ");
        warning.push_str(&file.display().to_string());
    }
    writeln!(err, "{warning}")?;
    Ok((outcome, Some(warning)))
}

fn record_failure(dir: &Path, slot: &str, pane: &str, tool: ToolKind, reason: &str) {
    let _ = crate::store::open(dir).append_event(&crate::tracked::event_line(
        &crate::tracked::EventFields {
            ts: crate::time::Timestamp::now(),
            actor: "ae",
            action: LAUNCH_FAILED_ACTION,
            target: slot,
            reference: "",
            actor_slot: "",
            actor_session: "",
            target_slot: slot,
            target_session: "",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: &format!(
                "launch prompt NOT delivered to {slot} ({}, pane {pane}): {reason}",
                tool.as_str()
            ),
            body_file: "",
        },
    ));
}

/// What one reading of a pane says about the tool typed into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    /// tmux's own forked child: the pane's command has not run yet.
    Forked,
    /// A shell, no answer, or ae's own binary on its way to the tool.
    Waiting,
    /// The tool, or a command that is none of the above.
    Started,
}

/// The reading of `current`, the pane's command, for `tool` typed into it.
pub(super) fn pane_start(current: &str, tool: &str, launched: &str) -> Start {
    // opencode's process reports as `opencode.exe` — its bun-built launcher.
    if current.strip_suffix(".exe").unwrap_or(current) == tool {
        return Start::Started;
    }
    if current == "tmux" {
        return Start::Forked;
    }
    if crate::watchdog::command_is_shell(current) || (!launched.is_empty() && current == launched) {
        return Start::Waiting;
    }
    Start::Started
}

/// Read until a reading is [`Start::Started`] or either budget is spent.
pub(super) fn await_start(
    mut read: impl FnMut() -> String,
    mut nap: impl FnMut(),
    tool: &str,
    launched: &str,
) {
    let (mut waiting, mut forked) = (0, 0);
    while waiting < START_POLLS && forked < FORK_POLLS {
        match pane_start(&read(), tool, launched) {
            Start::Started => return,
            Start::Waiting => waiting += 1,
            Start::Forked => forked += 1,
        }
        nap();
    }
}

/// Wait, briefly, for the tool's process to replace the pane's shell. `launched`
/// is the file name the pasted line launched under, from the same owner; empty
/// when the caller takes ae's own binary in the pane as the tool's start.
pub(crate) fn wait_for_agent_start(server: &ServerId, pane: &str, tool: ToolKind, launched: &str) {
    if !tool.adapter().input.wait_for_process {
        return;
    }
    // The pane runs ae's own binary before it runs the tool: `_run` composes
    // the command and `exec`s it, so for a moment `pane_current_command` is
    // the launched name rather than the tool.
    await_start(
        || {
            transport::observe_pane_probe(server, pane)
                .map(|probe| probe.command)
                .unwrap_or_default()
        },
        || std::thread::sleep(START_POLL),
        tool.as_str(),
        launched,
    );
}

#[cfg(test)]
mod tests {
    use super::{ServerId, ToolKind, deliver, ready_under_lock, recorded_launch};

    /// The re-proof needs every fact: the launch the seat still records is
    /// not enough while no server answers for its pane.
    #[test]
    fn the_recorded_launch_alone_does_not_prove_an_unreachable_pane_ready() {
        let dir = std::env::temp_dir().join(format!("ae-ready-proof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("meta"), "schema=2\nlaunch_id.main=L1\n").expect("meta");
        assert_eq!(
            recorded_launch(&dir, "main").as_deref(),
            Some("L1"),
            "the token matches"
        );
        let server = ServerId::Selected(crate::meta::Selector::Socket(dir.join("missing.sock")));
        let ready = ready_under_lock(
            &dir,
            (&server, "%1"),
            ("main", Some("L1")),
            (ToolKind::Claude, deliver::VoiceGate::OPEN),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ready, "no server answers for the pane");
    }
}
