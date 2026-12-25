//! Frozen acceptance: claude 2.1.358 draws the heading-less trust block of the
//! home folder with one more sentence. ae answers exactly that block, and a
//! changed one stays the human's.

#![allow(
    clippy::expect_used,
    reason = "fixture failures identify the missing prerequisite"
)]

use super::{Rig, fs, write};
use ae::watchdog::{HumanPrompt, TrustVariant, human_prompt_class};

const WIDE: &str = include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-120x40.txt");
/// The home sentence wraps here.
const NARROW: &str = include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-60x40.txt");
const FRAMES: [(&str, &str); 4] = [
    ("120x40", WIDE),
    (
        "180x50",
        include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-180x50.txt"),
    ),
    (
        "80x24",
        include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-80x24.txt"),
    ),
    ("60x40", NARROW),
];
const PROBE: &str = "/tmp/claude-home-trust-probe";
const HOME_ROW: &str = " This is your home folder, so Yes lasts for this session only.\n";
const CODE_ROW: &str = " Files here can run code without asking. Learn more\n";

fn yes_selected(frame: &str) -> String {
    swap(
        &swap(frame, " ❯ No, exit", "   No, exit"),
        "   Yes, I trust this folder",
        " ❯ Yes, I trust this folder",
    )
}

/// `frame` with its one `from` replaced, so a control never tests an unchanged frame.
fn swap(frame: &str, from: &str, to: &str) -> String {
    assert_eq!(frame.matches(from).count(), 1, "setup: one {from:?}");
    frame.replacen(from, to, 1)
}

fn read(frame: &str) -> Option<HumanPrompt> {
    human_prompt_class(frame, "claude")
}

#[test]
fn hometrust_each_measured_width_is_the_home_block_and_names_the_step_to_yes() {
    for (size, frame) in FRAMES {
        let prompt = read(frame).unwrap_or_else(|| panic!("{size}: a drawn prompt"));
        assert_eq!(prompt.differs, None, "{size}");
        let sighting = prompt
            .trust
            .unwrap_or_else(|| panic!("{size}: the measured home block is answerable"));
        assert_eq!(sighting.variant, TrustVariant::Home, "{size}");
        assert_eq!(sighting.folder, PROBE, "{size}");
        assert_eq!(sighting.wrapped, None, "{size}");
        assert_eq!(sighting.block, "", "{size}");
        assert!(
            sighting.toward_yes.is_some(),
            "{size}: the selection starts on No, so an arrow is owed"
        );
        let after = read(&yes_selected(frame))
            .and_then(|prompt| prompt.trust)
            .unwrap_or_else(|| panic!("{size}: the same block with Yes selected"));
        assert_eq!(after.toward_yes, None, "{size}: Yes is proven selected");
        assert_eq!(after.variant, TrustVariant::Home, "{size}");
    }
}

#[test]
fn hometrust_a_changed_or_untitled_home_block_authorizes_no_answer() {
    let both = format!("{HOME_ROW}{CODE_ROW}");
    for (case, frame) in [
        (
            "reworded",
            swap(WIDE, "for this session only.", "for every session."),
        ),
        (
            "reworded in the wrapped rest",
            swap(NARROW, "\n only.\n", "\n forever.\n"),
        ),
        (
            "swapped",
            swap(WIDE, &both, &format!("{CODE_ROW}{HOME_ROW}")),
        ),
        ("home row alone", swap(WIDE, CODE_ROW, "")),
        (
            "an unmeasured warning",
            swap(
                WIDE,
                CODE_ROW,
                &format!("{CODE_ROW} This folder also starts two servers.\n"),
            ),
        ),
    ] {
        let prompt = read(&frame).unwrap_or_else(|| panic!("{case}: still named for the human"));
        assert_eq!(prompt.trust, None, "{case}: never answered");
    }
    let yes = "   Yes, I trust this folder\n";
    for (case, frame) in [
        ("untitled", swap(WIDE, " Trust this folder?\n", "\n")),
        (
            "a third option",
            swap(WIDE, yes, &format!("{yes}   Always trust\n")),
        ),
    ] {
        assert_eq!(
            read(&frame).and_then(|prompt| prompt.trust),
            None,
            "{case}: never answered"
        );
    }
}

fn home_frame(rig: &Rig) -> String {
    let folder = fs::canonicalize(&rig.root).expect("fixture folder");
    swap(WIDE, PROBE, &folder.display().to_string())
}

/// The rig's HOME is its seat's own folder, as for the orchestrator.
#[test]
fn hometrust_the_watchdog_selects_yes_once_for_each_start() {
    let mut rig = Rig::new("hometrust", "claude", "normal");
    let frame = home_frame(&rig);
    write(rig.root.join("frame"), &frame);
    rig.repaint(&frame);
    rig.start_stepped();
    rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
    assert_eq!(rig.count("auto-trust"), 1, "one landed answer");
    assert_eq!(rig.count("auto-trust-reserved"), 1);
    assert_eq!(rig.wire(), b"\x1b[B\r", "down to Yes, then Enter");
    assert_eq!(rig.count("human-prompt"), 0);

    // The same block on the same start is spent, also for a new watchdog.
    rig.stop();
    rig.repaint(&frame);
    rig.start_stepped();
    rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
    assert_eq!(rig.wire(), b"\x1b[B\r", "one answer for one start");
    assert_eq!(rig.count("auto-trust-reserved"), 1);

    // Yes lasts for one session, so the next start is asked and answered again.
    rig.stop();
    rig.replace_meta("launch_id.main", "start-two");
    rig.repaint(&frame);
    rig.start_stepped();
    rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
    assert_eq!(rig.count("auto-trust"), 2, "the new start is answered");
    assert_eq!(rig.wire(), b"\x1b[B\r\x1b[B\r");
}

#[test]
fn hometrust_never_confirms_a_selection_it_did_not_prove() {
    for mode in ["stay-no", "drift"] {
        let mut rig = Rig::new(&format!("home-{mode}"), "claude", mode);
        let frame = home_frame(&rig);
        write(rig.root.join("frame"), &frame);
        rig.repaint(&frame);
        rig.start_stepped();
        rig.stepper.borrow_mut().as_mut().expect("stepper").steps(2);
        assert_eq!(rig.wire(), b"\x1b[B", "{mode}: the arrow, never Enter");
        assert_eq!(rig.count("auto-trust-failed"), 1, "{mode}");
        assert_eq!(rig.count("auto-trust"), 0, "{mode}");
    }
}
