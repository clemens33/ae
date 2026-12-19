//! The real list and brief routes show one reason for a lost relay read.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture damages and restores its own private journals"
)]

use super::relay_chat_spec::{Rig, words};
use std::fs;

const LABEL: &str = "relay replies unread:";

#[test]
fn rw_unknown_relay_evidence_is_visible_in_the_scoped_overviews() {
    let r = Rig::dispatcher("rwunknown");
    let _ = r.ask("please answer here");
    let read = |args: &[&str]| {
        let out = r.world.run(None, args, &[]);
        assert_eq!(out.0, Some(0), "{args:?}: {}", words(&out));
        out.1
    };
    for (journal, reason) in [
        (
            r.owner.tool.dir.join("events.jsonl"),
            "incomplete relay evidence",
        ),
        (r.caller.dir.join("events.jsonl"), "own journal incomplete"),
    ] {
        let whole = fs::read(&journal).expect("whole private journal");
        let mut partial = whole.clone();
        partial.extend_from_slice(b"{");
        fs::write(&journal, &partial).expect("partial private journal");
        let expected = format!("{LABEL} unknown ({reason})");
        for args in [
            &["list", "--all"][..],
            &["brief", "orch"][..],
            &["brief", "orch", "--full"][..],
            &["brief", "--all"][..],
        ] {
            let text = read(args);
            assert_eq!(text.matches(LABEL).count(), 1, "{args:?}: {text}");
            assert!(text.contains(&expected), "{args:?}: {text}");
        }
        assert!(!read(&["brief", &r.owner.home]).contains(LABEL));
        let json = read(&["list", "--all", "--json"]);
        assert!(!json.contains("unread_relays") && !json.contains(LABEL));
        fs::write(&journal, whole).expect("restore private journal");
        assert!(!read(&["list", "--all"]).contains(LABEL));
    }
}
