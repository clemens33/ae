//! FROZEN ACCEPTANCE (draftturn), the try after an API error: install byte-identically as
//! `tests/it/apistall_spec/draftturn_spec.rs`, with `mod draftturn_spec;` before the `include!` at
//! the end of `tests/it/apistall_spec.rs`.
//!
//! The watchdog tells the next error from the old one when it saw a turn run in between. A person
//! can type while that turn runs. The screen is recorded, see `tests/fixtures/draft-turn/README.md`.

use super::*;

/// The end of the recorded screen, from the row of the running turn down.
fn running_behind_text() -> &'static str {
    let frame = include_str!("../../fixtures/draft-turn/text-80x24-2.1.358.txt");
    let at = frame
        .find("✢ Mulling…")
        .unwrap_or_else(|| panic!("SETUP: a running turn: {frame}"));
    &frame[at..]
}

#[test]
fn a_turn_behind_typed_text_proves_the_try_without_its_echo() {
    let (rig, seat) = worker("api-text");
    let dir = rig.tool.dir.clone();
    seat.write("answer", "⏺ I read the plan.");
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    // The try works for so long that its echo leaves the screen.
    let files: String = (1..=40).fold(String::new(), |rows, at| {
        format!("{rows}\n     file-{at}.txt")
    });
    let work = format!("⏺ Bash(ls)\n  ⎿  file-0.txt{files}");
    seat.write("bottom", running_behind_text());
    seat.shows(&work, "");
    let screen = seat.screen(&rig);
    assert!(
        screen.contains("a thought") && !screen.contains("esc to interrupt"),
        "SETUP: text and no offer: {screen}"
    );
    watch.step();
    fs::remove_file(seat.dir.join("bottom")).expect("the box is empty again");
    seat.shows(&format!("{work}\n\n{}", error("claude")), RESEND);
    let screen = seat.screen(&rig);
    assert!(
        screen.contains(LOST) && !screen.contains(API_RETRY_TEXT),
        "SETUP: the error without the echo: {screen}"
    );
    goes_on(&rig, &dir, &seat, &mut watch, 2, 4);
    nobody_is_told(&dir, &seat, "the second try is on its way");
}
