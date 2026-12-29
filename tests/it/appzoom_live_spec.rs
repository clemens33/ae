//! The zoom is inside ae's application frame. Tmux's status and options
//! keep the values the private server owned before the toggle.
//!
//! One option of the pane is no trace of the zoom. The app says there whether a
//! rename may restart it now, and it says "no" for five seconds after each key.

use super::*;
use ae::theme::FLEET_STRIP_OPTION;

/// The word of the app about itself: a rename may restart it now.
const IDLE: &str = "@ae_chat_idle";

/// Every option of the server, the session, the window and the pane, without the
/// word of the app.
fn options(rig: &Rig, pane: &str) -> [String; 5] {
    let own = rig.tmux(&["show-options", "-p", "-t", pane]);
    let is_told = |row: &&str| row.split_whitespace().next() != Some(IDLE);
    let own: Vec<&str> = own.lines().filter(is_told).collect();
    [
        rig.tmux(&["show-options", "-s"]),
        rig.tmux(&["show-options", "-g"]),
        rig.tmux(&["show-options", "-t", &rig.name]),
        rig.tmux(&["show-options", "-w", "-t", pane]),
        own.join("\n"),
    ]
}

#[test]
fn zoom_draws_inside_the_app_and_leaves_tmux_options_unchanged() {
    let rig = Rig::new("appzoom", false);
    for (name, value) in [
        (FLEET_STRIP_OPTION, "zoom-fixture-fleet-strip"),
        ("status-left", "zoom-fixture-status"),
    ] {
        rig.tmux(&["set-option", "-t", &rig.name, name, value]);
    }
    let pane = rig.open_app();
    rig.wait(&pane, WAIT, "the real app draws its sidebar", |screen| {
        painted(screen, &rig.name)
    });
    let before = options(&rig, &pane);
    assert!(before[2].contains("zoom-fixture-fleet-strip"));
    assert!(before[2].contains("zoom-fixture-status"));

    rig.tmux(&["send-keys", "-t", &pane, "-l", "--", "X"]);
    rig.wait(&pane, WAIT, "X zooms the real app frame", |screen| {
        screen.lines().next().is_some_and(|header| {
            header.contains(&rig.name) && header.contains("X unzoom") && !header.contains('│')
        })
    });
    assert_eq!(options(&rig, &pane), before, "while zoomed");
    let why = "a zoomed app without a draft may be restarted";
    rig.wait(&pane, WAIT, why, |_| {
        let says = ["show-options", "-pqv", "-t", &pane, IDLE];
        rig.tmux(&says).trim() == "yes"
    });

    rig.tmux(&["send-keys", "-t", &pane, "-l", "--", "X"]);
    rig.wait(&pane, WAIT, "X restores the sidebar", |screen| {
        painted(screen, &rig.name)
    });
    assert_eq!(options(&rig, &pane), before, "after leaving zoom");
}
