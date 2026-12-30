//! Acceptance of what `ae app` says about itself as the chat window (slice `bcrash`): `draft` while
//! one of its editors holds unsent text. An editor keeps its text when it is closed.
//!
//! The expected words come from the contract, never from a run.

use super::{Rig, WAIT};
use crate::app_mode::writing;

/// What the person types and does not send.
const WORDS: &str = "look at the second log";

/// Red at `toggle.rs:230`: `no` also stands for an open editor without text, and for the first five
/// seconds after each key.
#[test]
fn the_app_says_that_an_editor_holds_unsent_text_until_the_text_is_gone() {
    let rig = Rig::new("bcapp", false);
    let pane = rig.open_app();
    let address = format!("to {}", rig.name);
    rig.wait(&pane, WAIT, "the composer", |screen| {
        screen.contains(&address)
    });
    let word = || {
        let says = ["show-options", "-pqv", "-t", &pane, "@ae_chat_idle"];
        rig.tmux(&says).trim().to_owned()
    };
    // The app publishes its word before it draws.
    let press = |keys: &[&str], drawn: &dyn Fn(&str) -> bool| {
        rig.tmux(&[&["send-keys", "-t", &pane][..], keys].concat());
        rig.wait(&pane, WAIT, &format!("a frame after {keys:?}"), drawn);
        word()
    };
    let open = press(&["i"], &writing);
    let typed = press(&["-l", "--", WORDS], &|screen| screen.contains(WORDS));
    let closed = press(&["Escape"], &|screen| !writing(screen));
    let again = press(&["i"], &writing);
    let cleared = press(&["C-u"], &|screen| !screen.contains(WORDS));
    assert_eq!(
        [open, typed, closed, again, cleared],
        ["no", "draft", "draft", "draft", "no"]
    );
    press(&["Escape"], &|screen| !writing(screen));
    let why = "an app without unsent text may be restarted";
    rig.wait(&pane, WAIT, why, |_| word() == "yes");
}
