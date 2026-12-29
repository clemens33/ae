//! One real launch with the lean switch on and an old `store` row: what the tool receives on its
//! argv, what `workspace.md` says on disk, and no shared file. The statements of the texts are
//! pinned in `freeteam_spec.rs`. This proves that the global config of a launch reaches them.

use std::time::Duration;

use super::{Rig, skip};

/// What the fake agent received, once the row that it writes after its argv is there.
fn received(rig: &Rig) -> String {
    for _ in 0..800 {
        let seen = std::fs::read_to_string(&rig.launched).unwrap_or_default();
        if seen.contains("CLAUDE_CONFIG_DIR=") {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the fake agent did not start")
}

#[test]
fn freeteam_a_real_launch_with_an_old_store_row_names_no_store() {
    if skip() {
        return;
    }
    let rig = Rig::new("freeteam", &["claude"], None);
    let config = std::fs::read_to_string(&rig.config).expect("the config of the rig");
    let switched = format!("{config}\n[features]\nstore = on\nlean = on\n");
    std::fs::write(&rig.config, switched).expect("a config with both rows");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfreeteam"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let printed = format!("{stdout}{stderr}").to_lowercase();
    assert!(!printed.contains("retired"), "a start says: {printed}");

    let told = received(&rig);
    let dir = rig.dir("lnfreeteam");
    let page = std::fs::read_to_string(dir.join("workspace.md")).unwrap_or_default();
    let shared = dir.join("shared.db");
    assert!(!page.is_empty(), "no workspace.md");
    for (place, text) in [("argv", &told), ("workspace.md", &page)] {
        for gone in ["sqlite3", "shared.db"] {
            assert!(!text.contains(gone), "{place} names {gone}: {text}");
        }
    }
    let words = told.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words.to_lowercase();
    for said in [
        "any seat may send to and ask any other seat",
        "one strong agent",
        "which item you own",
    ] {
        assert!(words.contains(said), "{said:?} is not on the argv: {told}");
    }
    for forced in ["a lead must never write product code", "if you start, stop"] {
        assert!(!words.contains(forced), "{forced:?} is still there: {told}");
    }
    assert!(!shared.exists(), "the launch created the shared file");
}
