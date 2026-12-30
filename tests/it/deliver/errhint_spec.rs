//! FROZEN ACCEPTANCE (errsign), the delivery: a seat of Claude Code 2.1.358 whose last turn failed
//! gets its messages, and words that a person typed into its box are never overwritten. Install
//! byte-identically as `tests/it/deliver/errhint_spec.rs`, with `mod errhint_spec;` in
//! `tests/it/deliver.rs`. The screens are those of `tests/it/errsign_spec.rs`.

use super::Rig;

macro_rules! screens {
    ($($name:literal),+ $(,)?) => {
        [$((
            $name,
            include_str!(concat!("../../fixtures/claude-api-error/", $name, "-2.1.358.esc")),
        )),+]
    };
}

#[test]
fn errsign_a_message_reaches_a_seat_whose_turn_failed() {
    for (name, screen) in screens![
        "hint-send-80x24",
        "hint-send-40x23",
        "hint-fixed-80x24",
        "hint-fixed-40x23",
    ] {
        let rig = Rig::with_frame(name, "claude", screen);
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "wake up"],
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        assert_eq!(code, Some(0), "{name}: {stderr}");
        assert!(rig.submitted().ends_with("wake up"), "{name}: the message");
        assert_eq!(rig.enter_count(), 1, "{name}: sent once");
    }
}

#[test]
fn errsign_the_words_that_a_person_typed_are_never_overwritten() {
    for (name, screen) in screens![
        "typed-end-80x24",
        "typed-end-40x23",
        "typed-home-80x24",
        "typed-home-40x23",
    ] {
        let rig = Rig::with_frame(name, "claude", screen);
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "overwrite me"],
            &[("AE_SEND_DEFER_SEC", "1")],
        );
        assert_eq!(code, Some(1), "{name}: {stderr}");
        assert!(
            stderr.contains("ABANDONED") && stderr.contains("22 content cells on 1 row"),
            "{name}: {stderr}"
        );
        assert!(rig.wire().is_empty(), "{name}: nothing reached the pane");
    }
}
