//! A refresh must be useful in the very folder where the seat got its conversation.

use super::{RefreshRig, await_compact, await_fact, conclude, fs, read, wait_checkpoint};
use std::path::Path;

pub(super) fn check_cwd(fixture: &RefreshRig, pid: u32, expected: &Path) {
    let witness = fixture
        .rig
        .scratch
        .join(format!("home-a/sessions/{pid}.json"));
    await_fact(
        "the Claude process publishes its own working directory",
        || witness.is_file().then_some(()),
    );
    let row = ae::json::parse(&read(&witness)).expect("process witness");
    assert_eq!(row.get_str("cwd"), expected.to_str(), "actual cwd of {pid}");
}

/// The pane starts in the seat checkout. Only that project holds the conversation.
/// Run exactly the words common to brief and list, including the agent name.
#[test]
fn refresh_runs_the_printed_command_in_the_seats_own_checkout() {
    let fixture = RefreshRig::in_project("rfown", "claude", "spawned.0", "checkout");
    let own = fs::canonicalize(fixture.rig.scratch.join("checkout")).expect("seat checkout");
    check_cwd(&fixture, fixture.initial_pid, &own);
    fixture.stale();
    let hint = fixture.way_back();
    assert_eq!(hint, format!("ae refresh {} scout", fixture.rig.session));
    let words: Vec<_> = hint.split_whitespace().collect();
    let child = fixture.start_command(None, &words[1..]);
    let (mut child, pid, ask) = wait_checkpoint(&fixture, child);
    check_cwd(&fixture, pid, &own);
    fixture.answer(&ask);
    await_compact(&fixture, &mut child);
    conclude(&fixture, child, pid, "human");
}

/// Even with the original transcript intact, a change to the recorded path
/// must neither offer a refresh nor stop the live tool.
#[test]
fn refresh_refuses_a_lost_or_redirected_checkout_before_it_stops_the_tool() {
    let fixture = RefreshRig::in_project("rfaway", "claude", "spawned.0", "checkout");
    fixture.stale();
    let command = format!("ae refresh {} scout", fixture.rig.session);
    let own = fixture.rig.scratch.join("checkout");
    let aside = fixture.rig.scratch.join("held");
    let session = fixture.rig.scratch.join("work");
    let refused = |why: &str| {
        let detail = fixture.refusal(None, &["scout"], "work-dir");
        assert!(
            detail.contains("work_dir.spawned.0") && detail.contains(why),
            "{detail}"
        );
        let hint = fixture.way_back();
        let path = fixture.rig.meta_row("work_dir.spawned.0");
        assert!(
            !path.is_empty() && hint.contains(&path) && !hint.contains("ae refresh"),
            "{why}: {hint}"
        );
    };
    fs::rename(&own, &aside).expect("remove the seat checkout from its recorded path");
    refused("recorded target gone");
    std::os::unix::fs::symlink(&session, &own).expect("link back to the session checkout");
    refused("recorded target destination changed");
    fs::remove_file(&own).expect("remove the link");
    // A real directory at the same path passes the path check. It still needs the file.
    fs::create_dir(&own).expect("a replacement checkout");
    let held = fixture.transcript.with_extension("held");
    fs::rename(&fixture.transcript, &held).expect("no conversation in this project");
    fixture.refuse(None, &["scout"], "store");
    fs::rename(&held, &fixture.transcript).expect("restore the conversation");
    fs::remove_dir(&own).expect("remove the replacement");
    fs::rename(&aside, &own).expect("restore the seat checkout");
    assert_eq!(
        fixture.way_back(),
        command,
        "the advice is back after repair"
    );
}
