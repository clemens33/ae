//! Durable steer evidence through the actual resume trim.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance creates and reads private session records"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::events::Event;
use crate::tracked::{SteerOrigin, SteerPhase, steer_states};

const FIRST: &str = "ae-20261215T000000Z-aabb0001";
const SECOND: &str = "ae-20261215T000000Z-aabb0002";
const THIRD: &str = "ae-20261215T000000Z-aabb0003";
const COPY: &[u8] = b"@lead Might already have been delivered";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "ast-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("SETUP: private trim directory");
        Self(path)
    }

    fn journal(&self) -> PathBuf {
        self.0.join("events.jsonl")
    }

    fn trimmed(&self, before: &str) -> String {
        fs::write(self.journal(), before).expect("SETUP: fixture journal");
        let _ = super::trim_notice_probe(&self.0);
        fs::read_to_string(self.journal()).expect("read the real trim output")
    }

    fn copy(&self, name: &str, body: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, body).expect("SETUP: leftover waiting record");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn line(id: &str, action: &str, summary: &str, extra: &str) -> String {
    format!(
        "{{\"ts\":\"2026-12-15T00:00:00Z\",\"actor\":\"console:local\",\"action\":\"{action}\",\"ref\":\"{id}\",\"summary\":\"{summary}\"{extra}}}\n"
    )
}

fn marker(id: &str, attempt: &str, bytes: &[u8], extra: &str) -> String {
    let digest = crate::install::sha256_hex(bytes);
    line(
        id,
        "steer-input",
        &format!("steer {attempt} {digest}"),
        extra,
    )
}

fn filler() -> String {
    let mut rows = String::new();
    for at in 0..1005 {
        writeln!(
            rows,
            "{{\"ts\":\"2026-12-15T00:00:10Z\",\"actor\":\"human\",\"action\":\"memo\",\"summary\":\"ordinary-{at}\"}}"
        )
        .expect("format ordinary history");
    }
    rows
}

fn cut(doc: &str) {
    assert!(
        !doc.contains("\"ordinary-0\""),
        "the actual trim must age out the prefix"
    );
    assert!(
        doc.contains("\"ordinary-1004\""),
        "the newer window must stay"
    );
}

fn folded(doc: &str, origin: SteerOrigin) -> crate::tracked::SteerStates {
    let events: Vec<_> = doc
        .lines()
        .map(|row| Event::parse_line_with_origin(row).expect("valid complete journal"))
        .collect();
    steer_states(&events, origin)
}

fn preserved_copy(path: &Path) {
    assert_eq!(fs::read(path).expect("the waiting copy still exists"), COPY);
}

#[test]
fn resume_trim_preserves_both_steer_attempts_and_their_withdrawal() {
    let original = marker(FIRST, "aabb0001", b"withdrawn bytes", "")
        + &line(FIRST, "steer-withdrawn", "steer aabb0001", "")
        + &marker(FIRST, "aabb0002", COPY, "")
        + &filler();
    let scratch = Scratch::new();
    let after = scratch.trimmed(&original);
    cut(&after);
    let steers = folded(&after, SteerOrigin::Console);
    assert_eq!(steers, folded(&original, SteerOrigin::Console));
    assert_eq!(
        steers.states[FIRST].phase,
        SteerPhase::Live("aabb0002".into())
    );
    assert!(steers.holds(&crate::install::sha256_hex(COPY)));
    assert!(!steers.holds(&crate::install::sha256_hex(b"withdrawn bytes")));
    assert_eq!(
        scratch.trimmed(&after),
        after,
        "a second resume keeps the same evidence"
    );
}

#[test]
fn resume_trim_keeps_terminal_steers_for_matching_copies_in_both_origins() {
    for (name, terminal, origin, extra) in [
        ("console.draft", "steer-closed", SteerOrigin::Console, ""),
        (
            "console.draft.0199c0de-aaaa-4890-abcd-ef0123456789",
            "ask",
            SteerOrigin::Web,
            ",\"origin\":\"web:local\"",
        ),
    ] {
        let scratch = Scratch::new();
        let orphan = scratch.copy(name, COPY);
        let original = marker(FIRST, "aabb0001", COPY, extra)
            + &line(FIRST, terminal, "the terminal witness", extra)
            + &marker(SECOND, "aabb0002", b"no matching draft", extra)
            + &line(SECOND, terminal, "the terminal witness", extra)
            + &filler();
        let after = scratch.trimmed(&original);
        cut(&after);
        let steers = folded(&after, origin);
        assert_eq!(
            steers.states.get(FIRST),
            folded(&original, origin).states.get(FIRST)
        );
        assert!(steers.holds(&crate::install::sha256_hex(COPY)));
        assert!(
            !steers.states.contains_key(SECOND),
            "terminal rows without a copy can age out"
        );
        preserved_copy(&orphan);
    }
}

#[test]
fn resume_trim_keeps_terminal_evidence_for_a_live_waiting_copy() {
    let scratch = Scratch::new();
    let record =
        crate::store::DraftRecord::open(&scratch.0, "0199c0de-aaaa-4890-abcd-ef0123456789")
            .expect("SETUP: lifetime hold of a live draft");
    record.publish(COPY).expect("SETUP: publish the live draft");
    let original =
        marker(FIRST, "aabb0001", COPY, "") + &line(FIRST, "ask", "verified", "") + &filler();
    let after = scratch.trimmed(&original);
    cut(&after);
    assert_eq!(
        folded(&after, SteerOrigin::Console),
        folded(&original, SteerOrigin::Console),
        "a live draft also needs to stay suppressed"
    );
    drop(record);
}

#[test]
fn resume_trim_keeps_terminal_evidence_when_the_copy_scan_is_uncertain() {
    for held_guard in [false, true] {
        let scratch = Scratch::new();
        let hold = held_guard.then(|| {
            crate::store::open(&scratch.0)
                .draft_mutation(Duration::ZERO)
                .expect("SETUP: another writer holds the draft guard")
        });
        if !held_guard {
            fs::create_dir(scratch.0.join("console.draft")).expect("SETUP: unreadable copy type");
        }
        let original =
            marker(FIRST, "aabb0001", COPY, "") + &line(FIRST, "ask", "verified", "") + &filler();
        let after = scratch.trimmed(&original);
        assert_eq!(
            folded(&after, SteerOrigin::Console),
            folded(&original, SteerOrigin::Console),
            "an unknown copy census cannot free the evidence"
        );
        drop(hold);
    }
}

#[test]
fn resume_trim_keeps_a_closed_indeterminate_digest_and_a_split_steer_unit() {
    let scratch = Scratch::new();
    let orphan = scratch.copy("console.draft", COPY);
    let original = line(FIRST, "steer-input", "broken marker", "")
        + &line(FIRST, "steer-closed", "closed", "")
        + &marker(SECOND, "aabb0002", b"no copy", "")
        + &filler()
        + &line(
            SECOND,
            "steer-closed",
            "close inside the retained window",
            "",
        );
    let after = scratch.trimmed(&original);
    cut(&after);
    let steers = folded(&after, SteerOrigin::Console);
    assert_eq!(steers, folded(&original, SteerOrigin::Console));
    assert!(steers.holds(&crate::install::sha256_hex(COPY)));
    preserved_copy(&orphan);
}

#[test]
fn resume_trim_keeps_live_and_damaged_steers_past_the_hold_cap() {
    let scratch = Scratch::new();
    let mut original = line("", "steer-input", "broken marker", "")
        + &line(THIRD, "steer-input", "broken marker", ",\"origin\":false");
    for at in 0..4001_u32 {
        original.push_str(&marker(
            &format!("ae-20261215T000000Z-{at:08x}"),
            "aabb0001",
            &at.to_le_bytes(),
            "",
        ));
    }
    original.push_str(&filler());
    let after = scratch.trimmed(&original);
    cut(&after);
    let local = folded(&after, SteerOrigin::Console);
    assert_eq!(local, folded(&original, SteerOrigin::Console));
    assert_eq!(local.states.len(), 4001);
    assert!(local.damaged);
    assert!(folded(&after, SteerOrigin::Web).damaged);
}

#[test]
fn resume_trim_cannot_commit_an_unfinished_withdrawal() {
    let scratch = Scratch::new();
    let copy = scratch.copy("console.draft", COPY);
    let old_marker = marker(FIRST, "aabb0001", COPY, "");
    let withdrawal = line(FIRST, "steer-withdrawn", "steer aabb0001", "");
    let torn = withdrawal.trim_end_matches('\n');
    let original = old_marker + &filler() + torn;
    let after = scratch.trimmed(&original);
    assert!(
        after.ends_with(torn),
        "trim must keep the original unfinished bytes"
    );
    assert_eq!(
        after, original,
        "a trim leaves a journal with a torn tail untouched"
    );
    preserved_copy(&copy);
    let complete = original + "\n";
    let then = scratch.trimmed(&complete);
    cut(&then);
    assert!(!folded(&then, SteerOrigin::Console).holds(&crate::install::sha256_hex(COPY)));
}
