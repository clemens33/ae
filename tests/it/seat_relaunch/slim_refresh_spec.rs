//! `ae refresh` of a slim seat: ae reads the core text before it ends the running client, and the
//! next client opens the same conversation in the slim form. Which reason word the refusal has and
//! whether a compaction follows stay open.

use super::{
    A, CONVERSATION, HarnessState, RefreshRig, ToolKind, await_fact, classify, read, set_row,
};
use crate::cli::bounded;
use std::fs;
use std::time::Duration;

const CORE: &str = "Hard limits of this fixture.\n1. Nothing leaves the folder.";

/// S9, S10.
#[test]
fn a_refresh_of_a_slim_seat_reads_the_core_text_before_it_stops_the_client() {
    let fixture = RefreshRig::new("rfthin", "claude", "spawned.0");
    let core = fixture.rig.scratch.join("slim-rules.md");
    set_row(&fixture.rig.dir.join("meta"), "slim.spawned.0", "on");
    let before = fixture.rig.tool_pid(&fixture.pane, "claude");
    assert_eq!(before, Some(fixture.initial_pid), "SETUP: one client");

    let refused = bounded(
        fixture.start_refresh(None, &["scout"]),
        Duration::from_secs(30),
    )
    .expect("a refusal returns at once");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(matches!(refused.status.code(), Some(1 | 2)), "{said}");
    assert!(said.contains("slim-rules.md"), "the missing file: {said}");
    assert_eq!(
        fixture.rig.tool_pid(&fixture.pane, "claude"),
        before,
        "the old client runs on"
    );
    assert!(fixture.phase("stopping").is_none(), "nothing was stopped");
    assert_eq!(fixture.id(), CONVERSATION);
    assert!(!core.exists(), "ae never writes a core text");

    fs::write(&core, CORE).expect("the owner writes a core text");
    let child = fixture.start_refresh(None, &["scout"]);
    let next = await_fact("a new client that shows its input box", || {
        let pid = fixture.rig.tool_pid(&fixture.pane, "claude");
        pid.filter(|pid| {
            Some(*pid) != before
                && fixture.rig.scratch.join(format!("argv.{pid}")).is_file()
                && classify(&fixture.rig.capture(&fixture.pane), ToolKind::Claude)
                    == HarnessState::Idle
        })
    });
    let argv = read(&fixture.rig.scratch.join(format!("argv.{next}")));
    let words: Vec<&str> = argv.split('\0').collect();
    assert_eq!(
        words
            .iter()
            .filter(|word| word.starts_with("--system-prompt-snapshot"))
            .count(),
        1,
        "{words:?}"
    );
    for pair in [
        ["--resume", CONVERSATION],
        ["--system-prompt-snapshot", "off"],
        ["--mcp-config", r#"{"mcpServers":{}}"#],
    ] {
        assert!(
            words.windows(2).any(|found| found == pair),
            "{pair:?}: {words:?}"
        );
    }
    assert!(words.contains(&"--no-chrome"), "{words:?}");
    assert_eq!(argv.matches(CORE).count(), 1, "the core text: {argv}");
    assert!(!argv.contains(A), "no workspace instructions: {argv}");
    drop(child);
}
