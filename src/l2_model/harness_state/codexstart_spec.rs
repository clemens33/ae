//! FROZEN ACCEPTANCE (bdead-hp), the start of Codex: install byte-identically as
//! `src/l2_model/harness_state/codexstart_spec.rs`, with `#[cfg(test)] mod codexstart_spec;` in
//! `src/l2_model/harness_state.rs`.
//!
//! The real Codex 0.180.0 draws its empty box before it is ready or asks about its folder. A launch
//! looks on while that box stands, so no ready Codex may pass for a starting one.

use super::codex_starting;

macro_rules! screen {
    ($name:literal) => {
        (
            $name,
            crate::sgr::plain_text(include_str!(concat!(
                "../../../tests/fixtures/",
                $name,
                ".esc"
            ))),
        )
    };
}

#[test]
fn codexstart_only_the_first_empty_box_is_a_start() {
    for (name, screen) in [
        screen!("codex-start/codex-start-0.180.0-80x24"),
        screen!("codex-start/codex-start-0.180.0-200x50"),
        screen!("codex-start/codex-start-0.180.0-39x23"),
        screen!("codex-start/codex-start-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-start-shaded-0.180.0-39x23"),
        screen!("own-enter/codex-narrow-clear"),
        screen!("own-enter/codex-tall-clear"),
    ] {
        assert!(codex_starting(&screen), "{name}: {screen}");
    }
    for (name, screen) in [
        screen!("codex-start/codex-ready-0.180.0-80x24"),
        screen!("codex-start/codex-ready-0.180.0-200x50"),
        screen!("codex-start/codex-ready-0.180.0-39x23"),
        screen!("codex-start/codex-ready-default-0.180.0-80x24"),
        screen!("codex-start/codex-ready-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-nova-0.180.0-39x23"),
        screen!("codex-start/codex-ready-shaded-folder-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-plain-0.180.0-200x50"),
        screen!("codex-trust/codex-trust-modal-0.180.0-80x24"),
    ] {
        assert!(!codex_starting(&screen), "{name}: {screen}");
    }
}

/// The rows that the real 0.180.0 drew under its box once it was ready, with settings of which no
/// screen is kept: a model that ae does not know, a status line without a model, and an empty one.
///
/// Kills: a launch that waits for the name of a known model.
#[test]
fn codexstart_a_ready_codex_needs_no_known_model() {
    let rule = "─".repeat(80);
    let over = |under: &str| {
        format!("  permissions: YOLO mode\n{rule}\n› Ask Codex to do anything\n{rule}\n{under}\n")
    };
    assert!(codex_starting(&over("  ? for shortcuts")), "setup: a start");
    let hint = "  ← for agents · ? for shortcuts                       ⚠ 1 warning · f2 to view";
    for under in [
        &format!("  gpt-6.9-nova high · ~/x\n{hint}"),
        &format!("  ~/x/folder\n{hint}"),
        "  ← for agents · ? for shortcuts   100% context left · ⚠ 1 warning · f2 to view",
    ] {
        let screen = over(under);
        assert!(!codex_starting(&screen), "{screen}");
    }
}
