//! The hold of a seat, judged from its record, its session file and its screen.
//!
//! Every cycle judges all its holds before the first turn it could send, so no
//! hold is carried from an earlier cycle: a new launch, a dead process or the
//! switch off ends it at once. The seat loop judges each seat again with its own
//! later look.

use std::collections::BTreeMap;

use super::{Carry, Cycle, capture_pane, launch_id_for};
use crate::harness_state::HarnessState;
use crate::tool::ToolKind;

/// The frame's word for the session file and the hook state.
pub(super) fn frame_word(
    capture: &str,
    bin: &str,
    frame: HarnessState,
    decayed: bool,
) -> &'static str {
    match frame {
        state if state.is_busy() => "busy",
        _ if !decayed
            && (crate::watchdog::failed_turn(capture, bin)
                || crate::watchdog::api_failure(capture, bin).is_some()) =>
        {
            "failed"
        }
        HarnessState::Idle => "idle",
        _ => "",
    }
}

/// The screen the hook state judges: a question outranks what the frame says.
pub(super) fn hook_screen(
    capture: &str,
    bin: &str,
    tool: ToolKind,
    word: &str,
) -> crate::hookstate::Screen {
    let asks = crate::watchdog::human_prompt_class(capture, bin).is_some()
        || tool == ToolKind::steered() && crate::watchdog::codex_approval(capture);
    crate::hookfile::screen(asks, word)
}

/// Only these tools have a record or a session file to judge.
pub(super) fn readable(tool: ToolKind) -> bool {
    tool.names_its_conversation() || tool == ToolKind::steered()
}

impl Cycle<'_> {
    /// Judge the hold of every seat with a proven start, and drop the rest.
    pub(super) fn judge_holds(
        &self,
        hooked: bool,
        (observed, table, meta): (
            &[crate::tmux::WatchPane],
            Option<&[crate::procs::Proc]>,
            &[u8],
        ),
        carry: &mut Carry,
    ) {
        let mut holds = BTreeMap::new();
        for pane in observed.iter().filter(|_| hooked) {
            let Some(slot) = pane.slot.as_deref() else {
                continue;
            };
            let bin = self.agent_bin(slot).unwrap_or_default();
            let tool = ToolKind::from_binary_name(&bin);
            let start = table
                .zip(pane.pane_pid)
                .zip(launch_id_for(&self.launch_ids, slot))
                .and_then(|((table, pid), launch)| {
                    crate::autotrust::start_of(table, pid, (slot, launch), &bin)
                });
            let Some(start) = start.filter(|_| readable(tool)) else {
                continue;
            };
            let capture = capture_pane(self.server, &pane.pane_id).0;
            let release = crate::harness_state::Release::Unproven;
            let frame = crate::harness_state::classify_seat(&capture, tool, &release);
            let word = frame_word(&capture, &bin, frame, false);
            let (held, ..) = crate::hookfile::held(
                self.meta_dir,
                meta,
                (slot, &start, tool),
                (self.server, &pane.pane_id),
                (
                    hook_screen(&capture, &bin, tool, word),
                    &mut carry.files,
                    carry.hooks.as_ref(),
                ),
            );
            holds.insert(slot.to_owned(), held);
        }
        *self.helper.holds.borrow_mut() = holds;
    }
}
