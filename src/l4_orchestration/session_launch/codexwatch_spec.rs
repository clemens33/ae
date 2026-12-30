//! FROZEN ACCEPTANCE (bdead-hp), the end of the watch: install byte-identically as
//! `src/l4_orchestration/session_launch/codexwatch_spec.rs`, with
//! `#[cfg(test)] mod codexwatch_spec;` in `src/l4_orchestration/session_launch.rs`.
//!
//! Codex draws an empty box first. Then it is ready, or it asks about its folder. Of these three
//! screens only the ready one tells a launch that nothing is left to answer.

use super::trust_composer;
use crate::tool::ToolKind;

macro_rules! screen {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../../tests/fixtures/", $name, ".esc")),
        )
    };
}

/// Kills: a watch that ends at the first empty box, and one that takes the question for a box,
/// because its selected answer is a bold `›` row too.
#[test]
fn codexwatch_only_a_ready_box_ends_the_watch() {
    for (name, screen) in [
        screen!("codex-start/codex-ready-0.180.0-80x24"),
        screen!("codex-start/codex-ready-0.180.0-200x50"),
        screen!("codex-start/codex-ready-0.180.0-39x23"),
        screen!("codex-start/codex-ready-default-0.180.0-80x24"),
        screen!("codex-start/codex-ready-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-nova-0.180.0-39x23"),
        screen!("codex-start/codex-ready-shaded-folder-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-plain-0.180.0-200x50"),
    ] {
        assert!(trust_composer(screen, ToolKind::Codex), "{name}: {screen}");
    }
    for (name, screen) in [
        screen!("codex-start/codex-start-0.180.0-80x24"),
        screen!("codex-start/codex-start-0.180.0-200x50"),
        screen!("codex-start/codex-start-0.180.0-39x23"),
        screen!("codex-start/codex-start-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-start-shaded-0.180.0-39x23"),
        screen!("codex-trust/codex-trust-modal-0.180.0-80x24"),
        screen!("codex-trust/codex-trust-modal-0.180.0-200x50"),
        screen!("codex-trust/codex-trust-modal-0.180.0-39x23"),
    ] {
        assert!(!trust_composer(screen, ToolKind::Codex), "{name}: {screen}");
    }
}
