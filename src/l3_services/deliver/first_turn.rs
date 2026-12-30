//! A pasted first turn of Codex. The live box appears before the trust
//! question can replace it. The model footer appears only after startup.
//! Keep one deadline and one paste across any handoff to `auto_trust`.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::harness_state;
use crate::inventory::ServerId;
use crate::tmux::Styling;
use crate::tool::{InputModel, ToolKind};
use crate::transport;
use crate::watchdog::HumanPrompt;

use super::{
    NOTICE_POLL, NotStaged, Occupancy, PROOF_CAP, Policy, PromptRead, Proof, READY_POLL, Stage,
    SubmitState, VoiceGate, lock_target, printed_rows, prompt_read, receipt, region,
    stage_into_empty, staged_verdict, submit_staged_with,
};

const LIMIT: Duration = Duration::from_secs(30);

/// Sessions share a tmux server and reuse slot names. Give each launching
/// process its own buffer so another launch cannot replace its first turn.
pub(crate) fn buffer_name(slot: &str) -> String {
    format!("ae-launch-{}-{slot}", std::process::id())
}

pub(crate) enum Hold {
    Waiting,
    Question(Box<HumanPrompt>),
    Failed(String),
    Gone,
}

pub(crate) struct Turn<'a> {
    proof: Proof<'a>,
    tool: ToolKind,
    started: Instant,
    pub(crate) stage: Stage,
    pub(crate) missing_footer: bool,
}

impl<'a> Turn<'a> {
    pub(crate) fn new(
        server: &'a ServerId,
        pane: &'a str,
        tool: ToolKind,
        payload: &'a str,
    ) -> Self {
        Self {
            proof: Proof {
                server,
                pane,
                model: tool.input_model(),
                chip: tool.adapter().input.paste_chip,
                payload,
            },
            tool,
            started: Instant::now(),
            stage: Stage::BeforeInput,
            missing_footer: false,
        }
    }

    pub(crate) fn remaining(&self) -> Duration {
        LIMIT.saturating_sub(self.started.elapsed())
    }

    pub(crate) fn pause(&self) {
        std::thread::sleep(self.remaining().min(READY_POLL));
    }

    fn clear(&self, capture: Option<&str>) -> Result<(), Hold> {
        match prompt_read(Some(self.tool), capture) {
            PromptRead::Drawn(asked) => Err(Hold::Question(Box::new(asked))),
            PromptRead::NoKnownPrompt => Ok(()),
            _ => Err(Hold::Waiting),
        }
    }

    /// The empty box and the model below it must be on this very screen.
    /// After a question hid our paste, read the footer below the draft too.
    /// Only the identity reader sees the placeholder in place of that draft.
    fn ready(&self) -> Result<bool, Hold> {
        let proof = &self.proof;
        let frame = transport::capture_screen(proof.server, proof.pane, Styling::Escapes)
            .ok_or(Hold::Waiting)?;
        self.clear(Some(&frame))?;
        let plain = printed_rows(&frame);
        let empty = if self.stage == Stage::BeforeInput {
            match region::occupancy(&frame, proof.model) {
                Occupancy::Occupied if self.remaining().is_zero() => {
                    return Err(Hold::Failed("the input box already holds text".to_owned()));
                }
                // Another delivery may still hold the lock, or Codex may
                // still show the launch handshake it queued before a seed.
                Occupancy::Occupied | Occupancy::Unreadable => return Err(Hold::Waiting),
                Occupancy::Idle => {}
            }
            // History search takes the paste while the box above it stays idle.
            if region::initializing(&plain, proof.model)
                || super::history_search(&frame, proof.model)
            {
                return Err(Hold::Waiting);
            }
            None
        } else {
            harness_state::empty_composer_row(self.tool)
                .and_then(|row| region::emptied(&frame, proof.model, row))
        };
        let footer = harness_state::current_identity(empty.as_deref().unwrap_or(&plain), self.tool)
            .model
            .is_some();
        if footer || self.remaining().is_zero() {
            Ok(footer)
        } else {
            Err(Hold::Waiting)
        }
    }

    /// The buffer load can take long enough for a question or draft to
    /// replace the empty box. Only the read AFTER it authorizes the paste.
    fn paste(&mut self, dir: &Path, slot: &str, current: &impl Fn() -> bool) -> Result<(), Hold> {
        let proof = &self.proof;
        receipt::mark(dir, proof.pane).map_err(|why| {
            Hold::Failed(format!("the pane's paste mark cannot be replaced ({why})"))
        })?;
        let mut footer = false;
        stage_into_empty(
            proof.server,
            (&buffer_name(slot), proof.payload.as_bytes()),
            proof.pane,
            (VoiceGate::OPEN, InputModel::Unmodelled, None),
            None,
            || match self.ready() {
                _ if !current() => Some(Hold::Gone),
                Ok(seen) => {
                    footer = seen;
                    None
                }
                Err(hold) => Some(hold),
            },
        )
        .map_err(|refused| match refused {
            NotStaged::Gone(hold) => hold,
            NotStaged::Failure(why) => Hold::Failed(format!("launch paste failed ({why:?})")),
        })?;
        self.stage = Stage::Pasted;
        self.missing_footer = !footer;
        Ok(())
    }

    /// Wait for the echo (measured up to 1.6 s). The capture that proves
    /// the text or its counted chip also rules out a human question. A
    /// retry may find that the previous Enter already took the turn.
    fn before_enter(&self, stage: Stage) -> Result<Option<SubmitState>, Hold> {
        let start = Instant::now();
        let mut previous = None;
        loop {
            let (capture, shown) = self.proof.read();
            self.clear(capture.as_deref())?;
            let verdict = staged_verdict(capture.as_deref(), self.proof.model);
            // A held turn can still show our whole paste. Codex will send
            // it itself, even if somebody else pressed Enter first.
            if (stage == Stage::Entered || shown.is_some()) && verdict != SubmitState::StillStaged {
                return Ok(Some(verdict));
            }
            if shown.is_some() {
                return Ok(None);
            }
            // A paste can be caught mid-draw. As in Proof::wait, require
            // two equal reads of other text, but never retry a changed
            // draft after an Enter, even across a handoff to auto_trust.
            let other = capture.filter(|_| verdict == SubmitState::StillStaged);
            if self.stage == Stage::Entered
                || stage == Stage::Entered
                || (other.is_some() && other == previous)
                || start.elapsed() >= PROOF_CAP
            {
                return Err(Hold::Failed(
                    "the box does not show exactly the pasted text; no further input".to_owned(),
                ));
            }
            previous = other;
            std::thread::sleep(NOTICE_POLL);
        }
    }

    /// Leave the lock free while starting and return it before the caller
    /// handles a question. Every new acquisition needs a fresh seat proof.
    pub(crate) fn attempt(
        &mut self,
        dir: &Path,
        slot: &str,
        same_launch: impl Fn() -> bool,
    ) -> Result<SubmitState, Hold> {
        self.ready()?;
        let _send = lock_target(dir, self.proof.pane, self.remaining())
            .ok_or_else(|| Hold::Failed("another delivery held the target lock".to_owned()))?;
        if !same_launch() {
            return Err(Hold::Gone);
        }
        if self.stage == Stage::BeforeInput {
            self.paste(dir, slot, &same_launch)?;
        } else {
            self.missing_footer |= !self.ready()?;
        }
        let mut stopped = Ok(SubmitState::StillStaged);
        let submitted = submit_staged_with(
            self.proof.server,
            self.proof.pane,
            (self.proof.model, VoiceGate::OPEN),
            Policy::DIRECT,
            |stage, _| {
                stopped = match self.before_enter(stage) {
                    Ok(None) if same_launch() => return true,
                    Ok(None) => Err(Hold::Gone),
                    Ok(Some(verdict)) => Ok(verdict),
                    Err(hold) => Err(hold),
                };
                false
            },
        );
        // A refusal before a retry means an Enter already went through.
        // A later question can hide its result, never undo that Enter.
        if submitted != Err(Stage::Pasted) {
            self.stage = Stage::Entered;
        }
        let mut result = submitted.map_or_else(|_| stopped, Ok);
        if let Ok(SubmitState::Unknown(_)) = result {
            // A question can also replace the box on the verification read.
            let frame =
                transport::capture_screen(self.proof.server, self.proof.pane, Styling::Escapes);
            if let Err(hold @ Hold::Question(_)) = self.clear(frame.as_deref()) {
                result = Err(hold);
            }
        }
        if !matches!(result, Err(Hold::Gone)) && !same_launch() {
            return Err(Hold::Gone);
        }
        result
    }
}
