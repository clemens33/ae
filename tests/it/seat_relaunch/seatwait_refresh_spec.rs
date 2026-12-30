//! A refresh names its own steps on the terminal (`'lead' was stopped and runs its conversation
//! again`), and it starts the tool with the steps of a relaunch (slice jroot).

use super::{RefreshRig, await_fact};
use crate::seat_relaunch::seatwait_spec::{shell_waits, slow_shells};
use crate::typed::{HELD, Shown, Typed};

/// Control, green before and after: a refresh keeps to its two lines.
///
/// Kills: a line about the start of a tool that a refresh shares with a relaunch.
#[test]
fn a_refresh_says_nothing_of_a_tool_that_starts_late() {
    let fixture = RefreshRig::new("swrefresh", "claude", "main");
    fixture.stale();
    let shell = slow_shells(&fixture.rig);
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
            == "zsh")
            .then_some(())
    });
    shell_waits(&fixture.rig, &fixture.pane);
    std::thread::sleep(HELD);
    assert!(typed.waits().is_empty(), "{}", typed.said());
    shell.open();
    await_fact("the first line of the refresh", || {
        let line = "ae refresh: 'lead' was stopped and runs its conversation again.";
        typed.said().contains(line).then_some(())
    });
    assert!(typed.waits().is_empty(), "{}", typed.said());
}
