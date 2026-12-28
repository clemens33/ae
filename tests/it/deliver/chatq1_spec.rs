#![allow(
    clippy::unwrap_used,
    reason = "fixture and positive-control failures stop the test"
)]
//! Queued delivery through the real request path and an instrumented pane.

use std::time::{Duration, Instant};

use ae::deliver::{self, DeferHeld, Delivered, Failure, Request, Shape};
use ae::tool::Composed;

use super::Rig;

const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const BODY: &str = "queue policy wire witness";
const CHIP: &str = "[Pasted Content 42 chars]";

fn frame(line: &str) -> String {
    assert!(IDLE.contains("❯\u{a0}"), "fixture has a Claude prompt");
    IDLE.replace("❯\u{a0}", &format!("❯\u{a0}{line}"))
}

fn attempt(rig: &Rig, queued: bool, defer: Duration) -> (Result<Delivered, Failure>, String) {
    let mut err = Vec::new();
    let server = rig.server();
    let request = Request {
        dir: &rig.dir,
        server: &server,
        pane: &rig.pane,
        logged_target: "tui",
        target_session: &rig.session,
        pane_slot: "main",
        own_session: &rig.session,
        action: "send",
        reference: "queue-policy",
        actor: "tui",
        body: BODY,
        shape: Shape::Send,
        defer,
        composed: Composed::NONE,
    };
    let result = if queued {
        deliver::deliver_queued(&request, &mut err)
    } else {
        deliver::deliver(&request, &mut err)
    };
    (result.unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn a_chip_that_reaches_the_composer_before_paste_never_gets_an_enter() {
    for (tag, queued) in [("cq-pre-queued", true), ("cq-pre-direct", false)] {
        let rig = Rig::with_frame(tag, "claude", IDLE);
        std::fs::write(rig.scratch.join("control"), frame(CHIP)).unwrap();
        rig.frame_barrier();
        rig.arm_frame("onenter", IDLE);
        let (result, err) = attempt(&rig, queued, Duration::from_secs(2));
        let wire = rig.wire();
        assert_eq!(
            result.err(),
            Some(Failure::Abandoned {
                held: DeferHeld::ComposerOccupied
            }),
            "{tag}: {err}"
        );
        assert!(wire.is_empty(), "{tag}: the draft received bytes {wire:?}");
    }
}

#[test]
fn a_staged_composer_gets_one_queued_enter_even_after_repeated_reads() {
    let staged = frame(&format!("⟦ae:msg from tui⟧\n  {BODY}"));
    for (policy, queued) in [("queued", true), ("direct", false)] {
        let rig = Rig::with_frame(&format!("cq-text-{policy}"), "claude", IDLE);
        rig.arm_frame("onpaste", &staged);
        rig.arm_frame("onenter", &staged);
        let (result, err) = attempt(&rig, queued, Duration::from_secs(2));
        let wire = rig.wire();
        assert!(
            wire.windows(BODY.len())
                .any(|bytes| bytes == BODY.as_bytes())
        );
        assert!(
            rig.transitions().contains("onenter"),
            "first Enter reached the pane"
        );
        if queued {
            assert!(
                matches!(result, Err(Failure::Unconfirmed { notice: false, .. })),
                "{result:?} {err}"
            );
            assert_eq!(rig.enter_count(), 1, "{err}");
        } else {
            assert!(
                rig.enter_count() > 1,
                "direct verification retries while ae's own paste stands: {err}"
            );
        }
    }
}

#[test]
fn queued_delivery_requires_a_positive_modelled_empty_read() {
    let unmodelled = Rig::with_frame("cq-unmodelled", "other", IDLE);
    let (result, err) = attempt(&unmodelled, true, Duration::ZERO);
    assert_eq!(
        result.err(),
        Some(Failure::Abandoned {
            held: DeferHeld::Unmodelled
        })
    );
    assert!(err.contains("has no readable input box"), "{err}");
    assert!(unmodelled.wire().is_empty());
    assert!(
        !unmodelled.dir.join("messages").exists(),
        "no recovery body published"
    );
    assert!(
        !unmodelled.send_lock_path().exists(),
        "no target lock taken"
    );
    assert!(
        attempt(&unmodelled, false, Duration::ZERO).0.is_ok(),
        "direct unmodelled control"
    );

    let unreadable = Rig::with_frame("cq-unreadable", "claude", "no composer here");
    assert_eq!(
        attempt(&unreadable, true, Duration::ZERO).0.err(),
        Some(Failure::Abandoned {
            held: DeferHeld::ComposerUnreadable
        })
    );
    assert!(unreadable.wire().is_empty());

    let idle = Rig::with_frame("cq-idle", "claude", IDLE);
    assert!(
        attempt(&idle, true, Duration::ZERO).0.is_ok(),
        "modelled-empty control"
    );
    assert!(!idle.wire().is_empty());
    assert_eq!(idle.enter_count(), 1);
}

#[test]
fn a_held_target_lock_expires_before_the_unattended_attempt_can_paste() {
    let rig = Rig::with_frame("cq-lock", "claude", IDLE);
    let path = rig.send_lock_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let hold = ae::store::lock(&path, Duration::ZERO).unwrap();
    let started = Instant::now();
    let (result, err) = attempt(&rig, true, Duration::ZERO);
    let elapsed = started.elapsed();
    drop(hold);
    assert_eq!(result.err(), Some(Failure::Lock), "{err}");
    assert!(
        elapsed >= Duration::from_secs(4),
        "early lock refusal: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(20),
        "used the direct lock budget: {elapsed:?}"
    );
    assert!(rig.wire().is_empty());
    assert!(
        attempt(&rig, true, Duration::ZERO).0.is_ok(),
        "released-lock control"
    );
}
