//! FROZEN ACCEPTANCE (draftturn), the watch of the orchestrator: install byte-identically as
//! `tests/it/idlerestart_spec/draftturn_spec.rs`, with `mod draftturn_spec;` at the end of
//! `tests/it/idlerestart_spec.rs`.
//!
//! A turn that runs behind text in the box is work, not a draft of an idle seat. The same clocks
//! and alerts hold as over an empty box. The screen is recorded, see
//! `tests/fixtures/draft-turn/README.md`.

use super::*;

const TYPED: &str = include_str!("../../fixtures/draft-turn/text-80x24-2.1.358.esc");

/// The tool draws `frame`, on which only the row of the turn holds `near`. The mode row is the last.
fn draws_turn(rig: &Rig, frame: &str, near: &str) {
    draws(rig, frame, near);
    wait_for("the whole screen", || {
        screen(rig).trim_end().ends_with("(shift+tab to cycle)")
    });
}

fn draws_typed(rig: &Rig) {
    draws_turn(rig, TYPED, "Mulling…");
}

/// The recorded turn with its clock at `minutes`. The notice at the right edge leaves after some
/// seconds. ae reads no clock above it.
fn clocked(minutes: u64) -> String {
    let (notice, word) = ("○ low · /effort", "Mulling… ");
    for part in [notice, word] {
        assert_eq!(TYPED.matches(part).count(), 1, "SETUP: one {part}");
    }
    let time = format!("{word}({minutes}m 5s · ↓ 3.0k tokens)");
    TYPED.replace(notice, "").replace(word, &time)
}

#[test]
fn a_turn_without_a_clock_behind_typed_text_is_never_stopped() {
    is_never_stopped("idle-text-turn", draws_typed);
}

/// Three hours ago ae pasted its question and pressed no Enter. Text still stands in the box while
/// the seat works on.
#[test]
fn a_turn_behind_a_held_question_is_told_as_running_work() {
    let (rig, _) = silent("idle-text-held");
    has_a_lead(&rig);
    draws_typed(&rig);
    holds_the_question(&rig, HOURS);
    let out = ends(alerts(&rig));
    assert_eq!(rows(&rig, ALERT_ACTION).len(), 1, "{}", words(&out));
    a_lead_was_told(&rig);
}

/// The timeline of the same test over a queued message: the grace of the question ends while the
/// clock of the turn still moves.
#[test]
fn a_moving_clock_behind_typed_text_protects_the_seat_until_it_stands_still() {
    let (rig, id) = conversation("idle-text-clock");
    age_start(&rig, 60 * 60);
    adds(&rig, 50 * 60, ROLE, "state", r#","ref":"working""#);
    owner_asked(&rig, 31 * 60);
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    for cycle in 1..=5 {
        let minutes = cycle * 5;
        draws_turn(&rig, &clocked(minutes), &format!("({minutes}m 5s"));
        let drawn = screen(&rig);
        assert!(
            turn_has_counter(&drawn, ToolKind::Claude),
            "SETUP: a clock that ae reads: {drawn}"
        );
        watch.stepper.step();
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(own_orders(&rig), 0, "the running turn protects the seat");
    // The last of these cycles saw the turn move, and ten awake minutes follow it.
    cycles_restart(&rig, &mut watch, 2);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}
