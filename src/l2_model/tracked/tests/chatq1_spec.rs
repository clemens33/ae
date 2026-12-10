//! The original Send seat stays bound through re-resolution and admission.
#![allow(
    clippy::unwrap_used,
    reason = "fixture and positive-control failures stop the test"
)]
#![allow(
    clippy::disallowed_methods,
    reason = "the fixture reads and replaces only its own session files"
)]

use std::path::Path;
use std::time::Duration;

use super::{sessions_root, viewer_at, words};
use crate::deliver::{Delivered, DeliveryVerification, Stage};
use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::time::Timestamp;
use crate::tmux::SessionIdentity;
use crate::tracked::{
    Bound, Carried, Extra, Failed, Kind, Receipt, Refused, Resolved, Sender, bind_ask,
    clear_test_hooks, run_carried, set_test_address_observation, set_test_delivery,
    set_test_resolve,
};

const SESSION: &str = "s";
const UUID: &str = "331f506c-eff2-4239-81fd-c4e3f7f6bf8e";
const SOCKET: &str = "/tmp/chatq1-unconnected.sock";
const ORIGINAL: &str = "launch-before-queue";
const PANE: &str = "%7";

fn server() -> ServerId {
    ServerId::Selected(Selector::Socket(SOCKET.into()))
}

fn route(pane: &str) -> Resolved {
    Resolved {
        pane: pane.into(),
        agent: "lead".into(),
        slot: "main".into(),
        session: SESSION.into(),
    }
}

fn sender() -> Sender {
    Sender {
        display: "console:local".into(),
        slot: String::new(),
        session: SESSION.into(),
    }
}

fn physical(created: &str) -> SessionIdentity {
    SessionIdentity {
        id: "$7".into(),
        created: created.into(),
    }
}

fn observe(created: &str) {
    set_test_address_observation(viewer_at(SOCKET, UUID), physical(created));
}

fn meta(launch: &str) -> String {
    format!("session={SESSION}\nsession_id={UUID}\nseat.main=lead\nlaunch_id.main={launch}\n")
}

fn bind(dir: &Path) -> Bound {
    observe("123");
    set_test_resolve(route(PANE), server());
    let bound = bind_ask(dir, SESSION, &sender(), &words(&["lead", "his question"])).unwrap();
    assert_eq!(bound.server, server());
    assert_eq!(bound.session, physical("123"));
    assert_eq!(bound.pane, PANE);
    assert_eq!(bound.slot, "main");
    assert_eq!(bound.name, "lead");
    assert_eq!(bound.launch, ORIGINAL);
    bound
}

struct Carry {
    code: u8,
    before: Option<String>,
    failed: Option<Failed>,
    receipt: Option<Receipt>,
    stderr: String,
}

fn carry(dir: &Path, bound: &Bound, tail: &[String]) -> Carry {
    let mut before = None;
    let mut failed = None;
    let mut receipt = None;
    let mut stderr = Vec::new();
    let code = run_carried(
        Kind::Ask,
        dir,
        tail,
        Some(&sender()),
        SESSION,
        Timestamp::from_epoch(1_781_000_000),
        9,
        Duration::ZERO,
        Extra {
            before: Some(&mut before),
            failed: Some(&mut failed),
            receipt: Some(&mut receipt),
            ..Extra::default()
        },
        Carried {
            queued: Some(bound),
            ..Carried::default()
        },
        &mut Vec::new(),
        &mut stderr,
    )
    .unwrap();
    Carry {
        code,
        before,
        failed,
        receipt,
        stderr: String::from_utf8(stderr).unwrap(),
    }
}

fn assert_proven_before_input(result: &Carry, field: &str) {
    assert_ne!(result.code, 0, "{}", result.stderr);
    let failed = result.failed.as_ref().unwrap();
    assert_eq!(
        failed.refused,
        Some(Refused {
            stage: Stage::BeforeInput,
            changed: true
        })
    );
    assert!(failed.said.contains(field), "{failed:?}");
    assert!(failed.wait.is_none());
}

fn assert_one_refusal(dir: &Path) {
    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert_eq!(
        events.matches(r#""action":"refused""#).count(),
        1,
        "{events}"
    );
    assert!(!events.contains(r#""action":"ask""#), "{events}");
    assert!(
        !dir.join("messages").exists(),
        "input recovery body was not created"
    );
}

#[test]
fn a_rerouted_pane_is_refused_before_any_delivery_begins() {
    let sessions = sessions_root("chatq1-route", &[(SESSION, &meta(ORIGINAL))]);
    let dir = sessions.join(SESSION);
    let bound = bind(&dir);
    set_test_resolve(route("%8"), server());
    set_test_delivery(Ok(Delivered {
        body_file: String::new(),
        framed: "must not be carried".into(),
        verification: DeliveryVerification::Verified,
    }));
    let result = carry(&dir, &bound, &words(&["lead", "his question"]));
    assert_proven_before_input(&result, "pane");
    assert!(result.receipt.is_none());
    assert!(
        result
            .before
            .as_deref()
            .is_some_and(|why| why.contains("pane"))
    );
    assert_one_refusal(&dir);
    clear_test_hooks();
    std::fs::remove_dir_all(sessions.parent().unwrap()).unwrap();
}

#[test]
fn a_replacement_cannot_be_readmitted_as_the_queued_seat() {
    for (tag, field) in [
        ("chatq1-launch", "launch"),
        ("chatq1-physical", "tmux session"),
        ("chatq1-name", "name"),
    ] {
        let sessions = sessions_root(tag, &[(SESSION, &meta(ORIGINAL))]);
        let dir = sessions.join(SESSION);
        let bound = bind(&dir);
        match field {
            "launch" => std::fs::write(dir.join("meta"), meta("replacement-launch")).unwrap(),
            "name" => {
                let mut viewer = viewer_at(SOCKET, UUID);
                viewer.agent = Some("replacement".into());
                set_test_address_observation(viewer, physical("123"));
                std::fs::write(
                    dir.join("meta"),
                    meta(ORIGINAL).replace("seat.main=lead", "seat.main=replacement"),
                )
                .unwrap();
            }
            _ => observe("456"),
        }
        set_test_resolve(route(PANE), server());
        let result = carry(&dir, &bound, &words(&["lead", "his question"]));
        assert_proven_before_input(&result, field);
        assert_one_refusal(&dir);
        clear_test_hooks();
        std::fs::remove_dir_all(sessions.parent().unwrap()).unwrap();
    }
}

#[test]
fn explicit_pre_input_usage_fills_the_before_receipt_with_its_words() {
    let sessions = sessions_root("chatq1-usage", &[(SESSION, &meta(ORIGINAL))]);
    let dir = sessions.join(SESSION);
    let bound = bind(&dir);
    let result = carry(&dir, &bound, &[]);
    assert_ne!(result.code, 0);
    assert!(result.receipt.is_none());
    assert!(result.failed.is_none());
    assert_eq!(
        result.before.as_deref().map(str::trim),
        Some(result.stderr.trim())
    );
    assert!(result.stderr.contains("Usage: ask"), "{}", result.stderr);
    clear_test_hooks();
    std::fs::remove_dir_all(sessions.parent().unwrap()).unwrap();
}

#[test]
fn a_bound_guard_reproves_the_physical_session_under_the_target_lock() {
    use crate::tracked::{AddressMode, Seat, admit_pinned};

    for (tag, stage) in [
        ("chatq1-before-key", Stage::BeforeInput),
        ("chatq1-after-paste", Stage::Pasted),
    ] {
        let sessions = sessions_root(tag, &[(SESSION, &meta(ORIGINAL))]);
        let dir = sessions.join(SESSION);
        let bound = bind(&dir);
        let target = route(PANE);
        let seat = Seat {
            slot: bound.slot.clone(),
            name: bound.name.clone(),
            launch: bound.launch.clone(),
        };
        let mut err = Vec::new();
        let guard = admit_pinned(
            &dir,
            &bound.server,
            &target,
            AddressMode::Owner,
            None,
            (Some(&seat), None),
            Some(&bound.session),
        )
        .unwrap()
        .acting("console:local");
        let held = crate::deliver::lock_target(&dir, PANE, Duration::ZERO).unwrap();
        assert!(
            guard.check_at(Stage::BeforeInput, &mut err).unwrap(),
            "unchanged bound seat passes the same check"
        );
        assert!(err.is_empty());
        observe("456");
        assert!(!guard.check_at(stage, &mut err).unwrap());
        assert!(
            guard.expected_lost.get(),
            "the replacement must be classified as proven"
        );
        assert!(String::from_utf8_lossy(&err).contains("tmux session"));
        observe("123");
        assert!(
            !guard.check_at(stage, &mut err).unwrap(),
            "one refusal fences all subsequent keys"
        );
        drop(held);
        assert_one_refusal(&dir);
        clear_test_hooks();
        std::fs::remove_dir_all(sessions.parent().unwrap()).unwrap();
    }
}
