//! A refresh names its own steps on the terminal (`'lead' was stopped and runs its conversation
//! again`), and it starts the tool with the steps of a relaunch (slice jroot).

use super::{RefreshRig, await_fact};
use crate::seat_relaunch::Rig;
use crate::seat_relaunch::seatwait_spec::{late_shells, shell_waits, slow_shells};
use crate::typed::{Gate, HELD, Shown, Typed};

/// A refresh whose new shell, `called` so by tmux, does not read for a while keeps to its two lines.
fn says_nothing(tag: &str, shells: fn(&Rig) -> Gate, called: &str) {
    let fixture = RefreshRig::new(tag, "claude", "main");
    fixture.stale();
    let shell = shells(&fixture.rig);
    shell.shut();
    let typed = Typed::new(
        |args: &[&str]| fixture.rig.tmux(args),
        &fixture.rig.scratch,
        fixture.command(None, &["refresh", &fixture.rig.session]),
        Shown::Errors,
    );
    await_fact("a shell that does not read", || {
        (fixture
            .rig
            .pane_fact(&fixture.pane, "#{pane_current_command}")
            == called)
            .then_some(())
    });
    if called == "zsh" {
        shell_waits(&fixture.rig, &fixture.pane);
    }
    std::thread::sleep(HELD);
    assert!(typed.waits().is_empty(), "{}", typed.said());
    shell.open();
    await_fact("the first line of the refresh", || {
        let line = "ae refresh: 'lead' was stopped and runs its conversation again.";
        typed.said().contains(line).then_some(())
    });
    assert!(typed.waits().is_empty(), "{}", typed.said());
}

/// Control, green before and after.
///
/// Kills: a line about the start of a tool that a refresh shares with a relaunch.
#[test]
fn a_refresh_says_nothing_of_a_tool_that_starts_late() {
    says_nothing("swrefresh", slow_shells, "zsh");
}

/// Control, green before and after.
///
/// Kills: a line about the shell after a stop that a refresh shares with a reseat.
#[test]
fn a_refresh_says_nothing_of_a_shell_that_is_not_idle() {
    says_nothing("swnotidle", late_shells, "startup");
}
