//! Specification of the unattended delivery budget and its typed refusals.

use std::time::Duration;

use crate::store;
use crate::tracked::{FailedFault, WaitClass};

use super::{
    DeferHeld, Failure, PaneLiveness, QUEUED_ATTEMPT_BOUND, QUEUED_DEFER, QUEUED_LOCK_WAIT,
    QUEUED_MARGIN, SUBMIT_SLEEP, Stage, notice_budget,
};

#[test]
fn the_quit_allowance_sums_owned_waits_including_the_notice_and_both_appends() {
    assert_eq!(QUEUED_DEFER, Duration::from_secs(5));
    assert_eq!(QUEUED_LOCK_WAIT, Duration::from_secs(5));
    assert_eq!(notice_budget(QUEUED_DEFER), Duration::from_secs(5));
    assert_eq!(SUBMIT_SLEEP, Duration::from_millis(1200));
    assert_eq!(store::LOCK_WAIT, Duration::from_secs(5));
    assert_eq!(QUEUED_MARGIN, Duration::from_millis(3800));
    assert_eq!(QUEUED_ATTEMPT_BOUND, Duration::from_secs(30));
    assert_eq!(
        QUEUED_ATTEMPT_BOUND,
        QUEUED_DEFER
            + QUEUED_LOCK_WAIT
            + notice_budget(QUEUED_DEFER)
            + SUBMIT_SLEEP
            + 2 * store::LOCK_WAIT
            + QUEUED_MARGIN
    );
}

#[test]
fn only_the_typed_no_input_outcomes_are_waitable() {
    use DeferHeld as Held;
    use WaitClass as Wait;
    for (held, expected) in [
        (Held::ComposerOccupied, Some(Wait::Draft)),
        (Held::ComposerUnreadable, Some(Wait::Unreadable)),
        (Held::Viewed, Some(Wait::Attention)),
        (Held::OccupiedAndViewed, Some(Wait::Draft)),
        (Held::UnreadableAndViewed, Some(Wait::Unreadable)),
        (Held::HumanPrompt, Some(Wait::Prompt)),
        (Held::CodexServiceWait, Some(Wait::Busy)),
        (Held::EscapedPrompt, None),
        (Held::EscapedServiceWait, None),
        (Held::EscapedUnreadable, None),
        (Held::Dictating, Some(Wait::Voice)),
        (Held::VoiceUnreadable, Some(Wait::Voice)),
        (Held::TurnRunning, Some(Wait::Busy)),
        (Held::Unmodelled, None),
    ] {
        let failure = Failure::Abandoned { held };
        assert_eq!(failure.waitable(), expected, "{held:?}");
        assert_eq!(failure.refused_at(), None, "{held:?}");
    }
    let file = || "fixture-body".to_owned();
    for (failure, wait) in [
        (Failure::DeadPane, Some(Wait::NotRunning)),
        (Failure::Unproven { body_file: file() }, None),
        (Failure::Storage, None),
        (Failure::Lock, Some(Wait::Lock)),
        (Failure::NoticeRefused { body_file: file() }, None),
        (Failure::Paste { body_file: file() }, None),
        (
            Failure::NotComposed {
                body_file: file(),
                blocker: None,
            },
            Some(Wait::Dialog),
        ),
        (
            Failure::Unconfirmed {
                body_file: file(),
                framed: "a line".into(),
                notice: false,
            },
            None,
        ),
        (
            Failure::Unconfirmed {
                body_file: file(),
                framed: "the notice".into(),
                notice: true,
            },
            None,
        ),
        (
            Failure::Unproved {
                body_file: file(),
                framed: "a line".into(),
            },
            None,
        ),
        (
            Failure::Gone {
                body_file: file(),
                stage: Stage::Pasted,
                liveness: PaneLiveness::Dead,
            },
            None,
        ),
    ] {
        assert_eq!(failure.waitable(), wait, "{failure:?}");
        assert_eq!(failure.refused_at(), None, "{failure:?}");
    }
    for stage in [Stage::BeforeInput, Stage::Pasted, Stage::Entered] {
        let failure = Failure::Refused {
            body_file: file(),
            stage,
        };
        assert_eq!(failure.waitable(), None);
        assert_eq!(failure.refused_at(), Some(stage));
    }
    for (class, word) in [
        (Wait::Draft, "draft"),
        (Wait::Attention, "attention"),
        (Wait::Unreadable, "unreadable"),
        (Wait::Prompt, "prompt"),
        (Wait::Busy, "busy"),
        (Wait::Voice, "voice"),
        (Wait::Lock, "lock"),
        (Wait::Dialog, "dialog"),
        (Wait::NotRunning, "not-running"),
        (Wait::Held, "held"),
        (Wait::CapFull, "cap-full"),
    ] {
        assert_eq!(class.word(), word);
    }
}

#[test]
fn a_queued_verification_reads_again_without_pressing_again() {
    use super::{Policy, SubmitState, Verified, verified_under};
    for read in 0..2 {
        assert!(matches!(
            verified_under(SubmitState::StillStaged, read, Policy::QUEUED),
            Verified::ReadAgain
        ));
        assert!(matches!(
            verified_under(SubmitState::StillStaged, read, Policy::DIRECT),
            Verified::PressAgain
        ));
        assert!(matches!(
            verified_under(SubmitState::Submitted, read, Policy::QUEUED),
            Verified::Done(SubmitState::Submitted)
        ));
    }
    assert!(matches!(
        verified_under(SubmitState::StillStaged, 2, Policy::QUEUED),
        Verified::Done(SubmitState::StillStaged)
    ));
}

#[test]
fn an_occupied_composer_uses_only_the_quiet_poll_budget() {
    use super::{Pace, Policy, Request, Shape, wait_for_quiet_paced_with};
    use crate::inventory::ServerId;
    use crate::meta::Selector;
    use crate::session_tmux::{Op, argv};
    use crate::tool::{Composed, InputModel, ToolKind};
    use crate::transport;
    use std::time::Instant;

    #[derive(Default)]
    struct Clock(Vec<Duration>);
    impl Pace for Clock {
        fn waited(&self) -> Duration {
            self.0.iter().sum()
        }
        fn pause(&mut self, duration: Duration) {
            self.0.push(duration);
        }
    }

    struct OwnedServer(ServerId);
    impl Drop for OwnedServer {
        fn drop(&mut self) {
            let _ = transport::fixture_tmux::end(&self.0);
        }
    }

    let dir = std::env::temp_dir();
    let server = OwnedServer(ServerId::Selected(Selector::Socket(
        dir.join(format!("cqv{}.sock", std::process::id())),
    )));
    let shell = ["/bin/sh", "-c", "printf '────────────────────────────────────────────────────────────\\n❯ a human draft\\n────────────────────────────────────────────────────────────\\n'; exec cat"].map(str::to_owned);
    let launch = argv(
        &server.0,
        &Op::NewDaemonSession {
            name: "cq-virtual",
            work_dir: "/tmp",
            command: &shell,
        },
    );
    let (ok, err) = transport::run_tmux_op(&launch);
    assert!(ok, "start private rig: {err}");
    let (model, tool) = (InputModel::BorderDelimited, Some(ToolKind::Claude));
    let started = Instant::now();
    while !matches!(
        super::read_occupancy(&server.0, "%0", model),
        super::Occupancy::Occupied
    ) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "fixture never drew its occupied composer"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let request = Request {
        dir: &dir,
        server: &server.0,
        pane: "%0",
        logged_target: "lead",
        target_session: "cq-virtual",
        pane_slot: "main",
        own_session: "cq-virtual",
        action: "send",
        reference: "virtual-budget",
        actor: "console:local",
        body: "an unattended line",
        shape: Shape::Send,
        defer: Duration::from_secs(5),
        composed: Composed::NONE,
    };
    let mut clock = Clock::default();
    let (held, spawns) = transport::spawns_during(|| {
        wait_for_quiet_paced_with(
            &request,
            (model, tool),
            None,
            Policy::QUEUED,
            &mut clock,
            &mut std::io::sink(),
        )
    });
    assert!(matches!(held, Ok(Some(snapshot)) if snapshot.held == DeferHeld::ComposerOccupied));
    assert_eq!(clock.waited(), Duration::from_secs(5));
    assert_eq!(clock.0, [400, 800, 1600, 2200].map(Duration::from_millis));
    assert_eq!(
        spawns
            .iter()
            .filter(|args| args.iter().any(|arg| arg == "capture-pane"))
            .count(),
        5,
        "one capture per quiet read: {spawns:?}"
    );
    assert!(
        !spawns
            .iter()
            .any(|args| args.iter().any(|arg| arg == "send-keys"))
    );
}
