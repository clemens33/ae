//! The effort step of the watchdog restarts a slim seat in its slim form: the same conversation
//! and the same added words, only the effort of the profile is another.

use super::*;

/// One line, because the stub writes the words of a start into one line.
const CORE: &str = "Hard limits of this fixture. Nothing leaves the folder.";

/// S10.
#[test]
fn an_effort_step_restarts_a_slim_seat_in_its_slim_form() {
    let seat = setup("effthin", "claude", "xhigh", "auto_effort = on");
    remap_main(&seat, "spawned.0", "scout");
    let rig = &seat.rig;
    put_row(rig, "slim.spawned.0", "on");
    std::fs::write(rig.scratch.join("slim-rules.md"), CORE).expect("the core text");
    let first = rig.launched();
    assert!(
        !first.contains("--no-chrome"),
        "SETUP: a normal start: {first}"
    );

    quota(&seat, 95.0, 0.0);
    let _daemon = watch(&seat);
    until(rig, || records(rig, "effort-applied").len() == 1);

    let launched = rig.launched();
    let down = launched.lines().last().expect("the words of the restart");
    assert!(down.contains(CONV), "the same conversation: {down}");
    for words in [
        "--effort high",
        "--no-chrome",
        "--strict-mcp-config",
        "--system-prompt-snapshot off",
        CORE,
    ] {
        assert_eq!(down.matches(words).count(), 1, "{words}: {down}");
    }
    assert_eq!(rig.meta_row("slim.spawned.0"), "on");
}
