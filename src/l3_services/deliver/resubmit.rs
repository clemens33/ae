//! The pane half of `resubmit`: whether one frame of a seat shows exactly the
//! bytes a receipt names, in a box at rest, and the one Enter that submits
//! them. It types, clears and edits nothing.
//!
//! WHAT THE COMPOSER PROOF CANNOT SEE: the pasted bytes are known exactly (the
//! receipt's digest), but a screen draws no blank at a row's end, none at a
//! soft wrap, and a newline exactly where the harness would wrap draws like the
//! wrap. Every other cell difference, an extra row or a paste chip bars the
//! key ([`payload::shown`] with chips off).

use std::path::Path;
use std::time::SystemTime;

use crate::harness_state::{self, CODEX_SERVICE_WAIT_REASON, HarnessState, Release};
use crate::inventory::ServerId;
use crate::tmux::Key;
use crate::tool::{PasteChip, ToolKind};
use crate::transport;

use super::{
    DeferHeld, PromptRead, SubmitState, VERIFY_POLL, VERIFY_RETRIES, VoiceGate, freshest_view,
    payload, prompt_hold, region, still_staged,
};

/// Why the key is barred: the class `resubmit` names, and its sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bar {
    pub(crate) class: &'static str,
    pub(crate) why: String,
    pub(crate) busy: bool,
}

impl Bar {
    fn busy(class: &'static str, why: &str) -> Self {
        Self {
            busy: true,
            ..Self::new(class, why)
        }
    }

    pub(crate) fn new(class: &'static str, why: impl Into<String>) -> Self {
        Self {
            class,
            why: why.into(),
            busy: false,
        }
    }
}

/// One capture of a pane, with what the prompt read said of it.
pub(crate) type Frame = (String, PromptRead);

/// The pane a key would go to, and the seat facts its frame is read with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pane<'a> {
    pub(crate) server: &'a ServerId,
    /// The pane id.
    pub(crate) id: &'a str,
    /// The seat's session directory.
    pub(crate) dir: &'a Path,
    pub(crate) slot: &'a str,
    pub(crate) tool: ToolKind,
}

/// One capture of `pane`, or `None` when it cannot be captured.
pub(crate) fn capture(at: Pane<'_>) -> Option<Frame> {
    let (capture, read) = prompt_hold(at.server, at.id, at.tool.input_model(), Some(at.tool));
    capture.map(|capture| (capture, read))
}

/// What bars the key, judged on the ONE capture `frame` holds, read under
/// `release`, plus the clients on the pane now. `None` lets it go: no prompt,
/// no dictation, the box shows `pasted` whole and alone, the rest of the screen
/// reads positively idle once that box is taken as empty, nobody looking at the
/// pane gave input lately, and tmux is in no mode on it.
pub(crate) fn barred(
    at: Pane<'_>,
    frame: Option<&Frame>,
    release: &Release,
    pasted: &str,
) -> Option<Bar> {
    let model = at.tool.input_model();
    let Some(rest) = harness_state::empty_composer_row(at.tool) else {
        return Some(Bar::new("tool", "ae reads no composer of this tool"));
    };
    let Some((capture, read)) = frame else {
        return Some(Bar::new("composer", "the pane cannot be captured"));
    };
    match read {
        PromptRead::NoKnownPrompt => {}
        PromptRead::Drawn(prompt) => {
            let question = crate::board::terminal_text(&prompt.question);
            return Some(Bar::new(
                "prompt",
                format!("a prompt only a human answers is drawn: {question}"),
            ));
        }
        PromptRead::CodexServiceWait => {
            return Some(Bar::busy("prompt", CODEX_SERVICE_WAIT_REASON));
        }
        PromptRead::Unmodelled => {
            return Some(Bar::new("tool", "ae reads no prompt of this tool"));
        }
        PromptRead::Unreadable => {
            return Some(Bar::new("prompt", "the prompt read failed"));
        }
    }
    if let Some(state) = VoiceGate::of(at.dir, at.slot, Some(at.tool)).held_by(Some(capture)) {
        return Some(Bar::new("dictation", DeferHeld::of_voice(state).halves()));
    }
    let drawing = payload::Drawing {
        model,
        chip: PasteChip::None,
        columns: transport::observe_pane_size(at.server, at.id).map(|size| size.width),
    };
    // A long turn can outlive any number of watchdog cycles. It must
    // not consume the automatic check even if the draft has changed.
    let idle = region::emptied(capture, model, rest)
        .map(|screen| harness_state::classify_seat(&screen, at.tool, release));
    if matches!(
        idle,
        Some(HarnessState::Busy | HarnessState::CodexServiceWait)
    ) {
        return Some(Bar::busy("not-idle", "the seat is still busy"));
    }
    if payload::shown(capture, drawing, pasted) != Some(payload::Shown::Text) {
        return Some(Bar::new(
            "composer",
            "the input box does not show exactly the text ae pasted",
        ));
    }
    if idle != Some(HarnessState::Idle) {
        return Some(Bar::new(
            "not-idle",
            "the pane does not read positively idle",
        ));
    }
    match input_age(at.server, at.id) {
        Ok(None) => {}
        Ok(Some(age)) => {
            let why = format!("a client on the pane gave input {age}s ago");
            return Some(Bar::new("viewed", why));
        }
        Err(()) => {
            return Some(Bar::new(
                "viewed",
                "the clients on the pane's server cannot be read",
            ));
        }
    }
    if transport::observe_pane_mode(at.server, at.id) != Some(false) {
        return Some(Bar::new(
            "viewed",
            "the pane is in a tmux mode, or tmux did not say",
        ));
    }
    None
}

/// How long ago a client viewing `pane` gave input, when that is inside the
/// view grace. `Err` when the clients or the clock cannot be read whole: unlike
/// a delivery's own gate, an unread listing is never an empty one.
fn input_age(server: &ServerId, pane: &str) -> Result<Option<i64>, ()> {
    let clients = transport::observe_clients_whole(server).ok_or(())?;
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(drop)?;
    let now = i64::try_from(since.as_secs()).unwrap_or(i64::MAX);
    Ok(freshest_view(&clients, pane, now))
}

/// One Enter and delivery's own verification reads, never a second key: what
/// the box read afterwards, or `None` when tmux did not confirm the key.
pub(crate) fn press(server: &ServerId, pane: &str, tool: ToolKind) -> Option<SubmitState> {
    transport::send_key(server, pane, Key::Enter).then(|| settled(server, pane, tool.input_model()))
}

/// Delivery's verification reads after a key: until the box no longer reads
/// staged, or the retries are spent.
pub(super) fn settled(
    server: &ServerId,
    pane: &str,
    model: crate::tool::InputModel,
) -> SubmitState {
    let mut seen = SubmitState::StillStaged;
    for _ in 0..=VERIFY_RETRIES {
        std::thread::sleep(VERIFY_POLL);
        seen = still_staged(server, pane, model);
        if seen != SubmitState::StillStaged {
            break;
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Pane, barred};
    use crate::deliver::PromptRead;
    use crate::harness_state::Release;
    use crate::inventory::ServerId;
    use crate::tool::ToolKind;

    const HOLDING: &str = include_str!(
        "../../../tests/fixtures/harness-state/claude-voice-holding-2.1.332-120x41.txt"
    );

    /// The class barring a key into a `tool` pane showing `frame`, for a gate
    /// that decides before any read of tmux.
    fn class(tool: ToolKind, frame: Option<(&str, PromptRead)>) -> Option<&'static str> {
        let at = Pane {
            server: &ServerId::Ambient,
            id: "%0",
            dir: Path::new("/nonexistent/ae"),
            slot: "main",
            tool,
        };
        let frame = frame.map(|(capture, read)| (capture.to_owned(), read));
        barred(at, frame.as_ref(), &Release::Unproven, "text").map(|bar| bar.class)
    }

    #[test]
    fn an_unread_tool_no_frame_an_unread_prompt_and_a_dictation_each_bar_the_key() {
        let drawn = |read| Some((HOLDING, read));
        assert_eq!(class(ToolKind::Unknown, None), Some("tool"));
        assert_eq!(class(ToolKind::Claude, None), Some("composer"));
        assert_eq!(
            class(ToolKind::Claude, drawn(PromptRead::Unreadable)),
            Some("prompt")
        );
        assert_eq!(
            class(ToolKind::Claude, drawn(PromptRead::Unmodelled)),
            Some("tool")
        );
        assert_eq!(
            class(ToolKind::Codex, drawn(PromptRead::CodexServiceWait)),
            Some("prompt")
        );
        assert_eq!(
            class(ToolKind::Claude, drawn(PromptRead::NoKnownPrompt)),
            Some("dictation")
        );
    }
}
