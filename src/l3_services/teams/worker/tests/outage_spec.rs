//! T5b P2: one durable connectivity episode, proof, settlement and the local delivery protocol.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::teams::{Effects, Halt, Notice, Unreadable, Worker};
use crate::telegram::inbound::{Origin, Refusal, Submit, Submitted};
use crate::telegram::routing::{Seat, Target};

use super::super::store::{HaltState, Local, LocalTarget, Post, Reach, parse_halt, render_halt};
use super::super::{LocalOutcome, ReachView, reach_line, read_reach};
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeEffects, FakeGateway, FakeWorld, ORCH_SID, OTHER_SID,
    PROFILE_TOOL, SEND_TOOL, Scratch, ScriptedReply, closed_loopback_endpoint, extract_nonce,
    reply_401, reply_http_status, reply_list, reply_profile, reply_send, reply_tool_error,
    root_item, session, strip_nonce_prefix,
};

const LOCAL_ID: &str = "0199c0de-4444-4890-abcd-ef0123456789";
const ROW: &str = "Teams gateway unreachable since 12:00Z";
const RECOVERY: &str = "ae bridge was unreachable from 12:00Z to 12:11Z; catching up";

fn down() -> ScriptedReply {
    reply_http_status(503, "Service Unavailable", b"fixture gateway failure")
}

fn profiles() -> Vec<ScriptedReply> {
    (0..12).map(|_| reply_profile(FAKE_ACCOUNT)).collect()
}

fn halt(state: &Path) -> HaltState {
    parse_halt(&fs::read_to_string(state.join("halt")).expect("read halt"))
        .expect("canonical halt state")
}

fn open(scratch: &Scratch, gateway: &FakeGateway, now: i64) -> Worker {
    Worker::open(scratch.client(&gateway.endpoint), &scratch.state, now).expect("open worker")
}

fn pinned(scratch: &Scratch) -> LocalTarget {
    LocalTarget {
        session_dir: scratch.root.join("sessions/orch"),
        session_id: ORCH_SID.to_owned(),
        seat: "lead".to_owned(),
    }
}

fn seed_reach(scratch: &Scratch, local: Local) {
    let path = scratch.state.join("halt");
    let mut existing = if path.exists() {
        halt(&scratch.state)
    } else {
        HaltState::default()
    };
    existing.reach = Some(Reach {
        start: BASE_TIME,
        told_local: local != Local::None,
        local,
    });
    fs::write(path, render_halt(&existing)).expect("plant durable outage");
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Delivery {
    target: LocalTarget,
    text: String,
    id: String,
}

struct LocalEffects {
    state: PathBuf,
    deliveries: Mutex<Vec<Delivery>>,
    replies: Mutex<VecDeque<Submitted>>,
    proof: Mutex<Result<bool, Unreadable>>,
}

impl LocalEffects {
    fn new(scratch: &Scratch, replies: Vec<Submitted>) -> Self {
        Self {
            state: scratch.state.clone(),
            deliveries: Mutex::new(Vec::new()),
            replies: Mutex::new(replies.into()),
            proof: Mutex::new(Ok(false)),
        }
    }

    fn deliveries(&self) -> Vec<Delivery> {
        self.deliveries.lock().expect("deliveries").clone()
    }

    fn set_proof(&self, value: Result<bool, Unreadable>) {
        *self.proof.lock().expect("proof") = value;
    }
}

impl Submit for LocalEffects {
    fn submit(&self, _target: &Target, _text: &str, _origin: &Origin) -> Submitted {
        panic!("outage diagnostic must use the tracked send, not a chat ask")
    }
}

impl Effects for LocalEffects {
    fn replayed(&self, _dir: &Path, _session_id: &str, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn quota(&self, _now: i64) -> String {
        "quota: fixture".to_owned()
    }

    fn mint(&self) -> String {
        LOCAL_ID.to_owned()
    }

    fn notify(&self, target: &LocalTarget, text: &str, id: &str) -> Submitted {
        let reach = halt(&self.state).reach.expect("outage before notify");
        assert!(
            matches!(reach.local, Local::Delivering { id: ref reserved, target: ref pinned, .. } if reserved == id && pinned == target),
            "durable delivering must precede potential input"
        );
        self.deliveries.lock().expect("deliveries").push(Delivery {
            target: target.clone(),
            text: text.to_owned(),
            id: id.to_owned(),
        });
        self.replies
            .lock()
            .expect("replies")
            .pop_front()
            .unwrap_or_else(|| Submitted::Sent {
                id: id.to_owned(),
                seat: target.seat.clone(),
                note: None,
            })
    }

    fn notified(&self, target: &LocalTarget, id: &str) -> Result<bool, Unreadable> {
        assert_eq!(id, LOCAL_ID);
        assert!(target.session_dir.ends_with("sessions/orch"));
        assert_eq!(target.session_id, ORCH_SID);
        assert_eq!(target.seat, "lead");
        *self.proof.lock().expect("proof")
    }
}

#[test]
fn connect_failure_opens_reach_and_mixed_failures_tell_at_the_exact_boundary() {
    let scratch = Scratch::new("reach-connect");
    let effects = LocalEffects::new(&scratch, vec![]);
    let world = FakeWorld::with_orch(&scratch.root);
    let mut disconnected = Worker::open(
        scratch.client(&closed_loopback_endpoint()),
        &scratch.state,
        BASE_TIME,
    )
    .expect("open closed endpoint");
    let _ = disconnected.cycle(BASE_TIME, &world, &effects);
    assert_eq!(disconnected.status().reach, Some(BASE_TIME));
    assert!(disconnected.sends_held());
    assert_eq!(disconnected.status().last_ok, None);
    assert!(effects.deliveries().is_empty());

    let mixed = Scratch::new("reach-mixed");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![ScriptedReply::DropAfterRead, down(), down(), down()],
        vec![],
    );
    let effects = LocalEffects::new(&mixed, vec![]);
    let mut roles = FakeWorld::with_orch(&mixed.root);
    roles
        .sessions
        .insert(0, session(&mixed.root, "aaa-other", OTHER_SID, true));
    let mut worker = open(&mixed, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &roles, &effects);
    assert_eq!(worker.status().reach, Some(BASE_TIME));
    assert_eq!(
        worker.status().last_ok,
        None,
        "hidden list profile is not a successful worker operation"
    );
    let _ = worker.cycle(BASE_TIME + 599, &roles, &effects);
    assert_eq!(worker.status().reach, Some(BASE_TIME));
    assert!(effects.deliveries().is_empty(), "599 seconds");
    drop(worker);

    let mut revived = open(&mixed, &gateway, BASE_TIME + 600);
    let _ = revived.cycle(BASE_TIME + 600, &roles, &effects);
    assert_eq!(
        effects.deliveries(),
        vec![Delivery {
            target: pinned(&mixed),
            text: ROW.to_owned(),
            id: LOCAL_ID.to_owned()
        }]
    );
    let stored = halt(&mixed.state).reach.expect("outage remains open");
    assert_eq!(stored.start, BASE_TIME);
    assert!(stored.told_local);
    assert_eq!(stored.local, Local::Done);
    drop(revived);
    let mut revived = open(&mixed, &gateway, BASE_TIME + 660);
    let _ = revived.cycle(BASE_TIME + 660, &roles, &effects);
    assert_eq!(effects.deliveries().len(), 1);
    assert!(gateway.sent_bodies().is_empty());
}

#[test]
fn close_after_threshold_without_a_due_failure_posts_exact_text_without_local_row() {
    let scratch = Scratch::new("reach-close");
    let persisted = scratch.state.clone();
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![down(), down(), reply_list(vec![], false, None)],
        vec![ScriptedReply::WithHook {
            hook: Box::new(move || {
                let state = halt(&persisted);
                assert!(state.reach.is_none(), "close is durable before dispatch");
                assert!(state.episodes.iter().any(|e| e.key.starts_with("outage#")
                    && matches!(&e.post, Post::Owed { text, .. } if text == RECOVERY)));
            }),
            reply: Box::new(reply_send("recovery-root")),
        }],
    );
    let effects = LocalEffects::new(&scratch, vec![]);
    let world = FakeWorld::with_orch(&scratch.root);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    for now in [BASE_TIME, BASE_TIME + 300] {
        let _ = worker.cycle(now, &world, &effects);
        assert!(worker.sends_held());
    }
    let _ = worker.cycle(BASE_TIME + 700, &world, &effects);
    assert_eq!(worker.status().reach, None);
    assert_eq!(worker.status().last_ok, Some(BASE_TIME + 700));
    assert!(!worker.sends_held());
    assert!(effects.deliveries().is_empty());
    let bodies = gateway.sent_bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(strip_nonce_prefix(&bodies[0]), Some(RECOVERY));
}

#[test]
fn close_below_threshold_and_clock_setback_owe_no_recovery() {
    for (tag, start, end) in [
        ("short", BASE_TIME, BASE_TIME + 599),
        ("setback", BASE_TIME + 30, BASE_TIME + 1),
    ] {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(
            profiles(),
            vec![down(), reply_list(vec![], false, None)],
            vec![],
        );
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = LocalEffects::new(&scratch, vec![]);
        let mut worker = open(&scratch, &gateway, BASE_TIME);
        let _ = worker.cycle(start, &world, &effects);
        assert_eq!(worker.status().reach, Some(start));
        let _ = worker.cycle(end, &world, &effects);
        assert_eq!(worker.status().reach, None);
        assert_eq!(worker.status().last_ok, Some(end));
        assert!(!worker.sends_held());
        assert!(halt(&scratch.state).episodes.is_empty());
        assert!(gateway.sent_bodies().is_empty());
        assert!(effects.deliveries().is_empty());
    }
}

#[test]
fn auth_during_outage_keeps_it_open_until_the_due_profile_proof() {
    let scratch = Scratch::new("reach-auth");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![down(), reply_401(), reply_list(vec![], false, None)],
        vec![reply_send("recovery")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = LocalEffects::new(&scratch, vec![]);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 300, &world, &effects);
    assert!(worker.status().halts.contains(&Halt::Auth));
    assert_eq!(worker.status().reach, Some(BASE_TIME));
    let before = gateway.requests().len();
    let _ = worker.cycle(BASE_TIME + 899, &world, &effects);
    assert_eq!(gateway.requests().len(), before);
    let _ = worker.cycle(BASE_TIME + 900, &world, &effects);
    assert_eq!(gateway.tool_names()[before], PROFILE_TOOL);
    assert!(worker.status().halts.is_empty());
    assert_eq!(worker.status().reach, None);
    assert_eq!(worker.status().last_ok, Some(BASE_TIME + 900));
    let sent = gateway.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        strip_nonce_prefix(&sent[0]),
        Some("ae bridge was unreachable from 12:00Z to 12:15Z; catching up")
    );
    assert!(effects.deliveries().is_empty());
}

#[test]
fn old_ledger_owners_wait_while_open_and_recovery_goes_first() {
    let scratch = Scratch::new("reach-priority");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![
            reply_list(
                vec![
                    root_item("old-list", BASE_TIME - 2, FAKE_ACCOUNT, "/list"),
                    root_item("old-quota", BASE_TIME - 1, FAKE_ACCOUNT, "/quota"),
                ],
                false,
                None,
            ),
            down(),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "rate_limited Retry after 60 seconds."),
            reply_send("recover"),
            reply_send("older-one"),
            reply_send("older-two"),
            reply_send("outbound-one"),
            reply_send("outbound-two"),
        ],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let settings = scratch.load_settings_for(&gateway.endpoint, &[FAKE_ACCOUNT]);
    let dir = &world.sessions[0].dir;
    plant_orch_meta(dir);
    append_row(dir, BASE_TIME + 1, "outbound first");
    append_row(dir, BASE_TIME + 2, "outbound second");
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let mut pumps =
        crate::teams::Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("pumps");
    let _ = worker.cycle(BASE_TIME, &world, &effects);
    assert_eq!(
        gateway.sent_bodies().len(),
        1,
        "both old roots are now owed, first was refused by rate"
    );
    drop(worker);
    seed_reach(&scratch, Local::None);
    let mut worker = open(&scratch, &gateway, BASE_TIME + 300);
    let _ = worker.cycle(BASE_TIME + 300, &world, &effects);
    let _ = pumps.pass(&mut worker, BASE_TIME + 300, &world, &scratch.config_path());
    assert_eq!(
        gateway.sent_bodies().len(),
        1,
        "no ordinary send during outage"
    );
    let _ = worker.cycle(BASE_TIME + 700, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 701, &world, &effects);
    for _ in 0..3 {
        let _ = pumps.pass(&mut worker, BASE_TIME + 702, &world, &scratch.config_path());
    }
    let sent = gateway.sent_bodies();
    assert_eq!(sent.len(), 6);
    assert_eq!(strip_nonce_prefix(&sent[1]), Some(RECOVERY));
    assert_eq!(strip_nonce_prefix(&sent[2]), strip_nonce_prefix(&sent[0]));
    assert!(sent[3].contains("quota: synthetic"));
    assert!(sent[4].contains("outbound first"));
    assert!(sent[5].contains("outbound second"));
    assert!(!worker.sends_held());
}

#[test]
fn inbound_ambiguous_recovery_waits_across_reopen_until_scan_proves_nonce() {
    let scratch = Scratch::new("reach-ambiguous");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![
            down(),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
        ],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = LocalEffects::new(&scratch, vec![]);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 700, &world, &effects);
    assert!(worker.sends_held());
    let sent = gateway.sent_bodies();
    assert_eq!(sent.len(), 1);
    let nonce = extract_nonce(&sent[0]).expect("recovery nonce");
    assert_eq!(worker.status().unresolved, vec![nonce]);
    drop(worker);

    let mut worker = open(&scratch, &gateway, BASE_TIME + 750);
    for now in [750, 810, 870] {
        let _ = worker.cycle(BASE_TIME + now, &world, &effects);
        assert!(worker.sends_held());
        assert_eq!(gateway.sent_bodies().len(), 1);
    }
    gateway.push_list(reply_list(
        vec![root_item(
            "recovery-proven",
            BASE_TIME + 900,
            FAKE_ACCOUNT,
            &sent[0],
        )],
        false,
        None,
    ));
    let _ = worker.cycle(BASE_TIME + 930, &world, &effects);
    assert!(worker.status().unresolved.is_empty());
    assert!(!worker.sends_held(), "settled recovery releases rows");
    assert_eq!(gateway.sent_bodies().len(), 1);
}

#[test]
fn outbound_only_profile_proof_and_hour_resend_keep_old_intent_but_release_rows() {
    let scratch = Scratch::new("reach-outbound");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![],
        vec![ScriptedReply::DropAfterRead, reply_send("recovery-resend")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = LocalEffects::new(&scratch, vec![]);
    let worker = Worker::open(
        scratch.client_outbound_only(&gateway.endpoint),
        &scratch.state,
        BASE_TIME,
    )
    .expect("bind");
    drop(worker);
    seed_reach(&scratch, Local::None);
    let mut worker = Worker::open(
        scratch.client_outbound_only(&gateway.endpoint),
        &scratch.state,
        BASE_TIME + 700,
    )
    .expect("reopen");
    let _ = worker.cycle(BASE_TIME + 700, &world, &effects);
    assert_eq!(
        gateway.tool_names().first().map(String::as_str),
        Some(PROFILE_TOOL)
    );
    assert_eq!(gateway.sent_bodies().len(), 1);
    assert!(worker.sends_held());
    let old_nonce = extract_nonce(&gateway.sent_bodies()[0]).expect("first nonce");
    let _ = worker.cycle(BASE_TIME + 760, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 4299, &world, &effects);
    assert_eq!(gateway.sent_bodies().len(), 1);
    assert!(worker.sends_held());
    let _ = worker.cycle(BASE_TIME + 4300, &world, &effects);
    let sent = gateway.sent_bodies();
    assert_eq!(sent.len(), 2);
    assert_eq!(strip_nonce_prefix(&sent[0]), Some(RECOVERY));
    assert_eq!(strip_nonce_prefix(&sent[1]), Some(RECOVERY));
    assert_ne!(extract_nonce(&sent[1]).as_ref(), Some(&old_nonce));
    assert_eq!(worker.status().unresolved, vec![old_nonce]);
    assert!(!worker.sends_held());
    assert!(gateway.list_cursors().is_empty());
}

#[test]
fn permanently_refused_recovery_is_skipped_and_releases_the_barrier() {
    let scratch = Scratch::new("reach-skipped");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![
            down(),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "invalid_argument fixture"),
            reply_tool_error(SEND_TOOL, "invalid_argument fixture"),
        ],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = LocalEffects::new(&scratch, vec![]);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &world, &effects);
    let first = worker.cycle(BASE_TIME + 700, &world, &effects);
    assert!(worker.sends_held());
    let second = worker.cycle(BASE_TIME + 760, &world, &effects);
    assert!(
        first
            .notices
            .iter()
            .chain(&second.notices)
            .any(|n| *n == Notice::PostSkipped)
    );
    assert!(!worker.sends_held());
    assert_eq!(gateway.sent_bodies().len(), 2);
    assert!(
        halt(&scratch.state)
            .episodes
            .iter()
            .any(|e| e.key.starts_with("outage#") && e.post == Post::Skipped)
    );
    assert!(!scratch.alerts_text().is_empty());
}

#[test]
fn no_delivery_to_vacant_or_unproven_roles_then_the_proven_seat_gets_the_row() {
    let scratch = Scratch::new("reach-role");
    let gateway = FakeGateway::by_tool(profiles(), (0..7).map(|_| down()).collect(), vec![]);
    let effects = LocalEffects::new(&scratch, vec![]);
    let proven = FakeWorld::with_orch(&scratch.root);
    let vacant = FakeWorld::vacant(proven.sessions.clone());
    let mut unproven = vacant.clone();
    unproven.seat = Seat::Unproven("fixture ambiguity".to_owned());
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &vacant, &effects);
    let mut notices = Vec::new();
    for (offset, world) in [
        (600, &vacant),
        (660, &vacant),
        (720, &unproven),
        (780, &unproven),
    ] {
        notices.extend(worker.cycle(BASE_TIME + offset, world, &effects).notices);
    }
    assert!(effects.deliveries().is_empty());
    assert_eq!(
        notices
            .iter()
            .filter(|n| **n == Notice::OutageDelivery(LocalOutcome::Vacant))
            .count(),
        1
    );
    assert_eq!(
        notices
            .iter()
            .filter(|n| **n == Notice::OutageDelivery(LocalOutcome::Unproven))
            .count(),
        1
    );
    let _ = worker.cycle(BASE_TIME + 840, &proven, &effects);
    assert_eq!(effects.deliveries().len(), 1);
    assert_eq!(effects.deliveries()[0].target, pinned(&scratch));
}

#[test]
fn definite_preinput_refusals_retry_three_times_with_same_id_and_never_retarget() {
    let scratch = Scratch::new("reach-no");
    let gateway = FakeGateway::by_tool(profiles(), (0..6).map(|_| down()).collect(), vec![]);
    let effects = LocalEffects::new(
        &scratch,
        vec![Submitted::No(Refusal::Transient, String::new()); 3],
    );
    let first = FakeWorld::with_orch(&scratch.root);
    let next = session(&scratch.root, "new-orch", OTHER_SID, true);
    let changed = FakeWorld {
        sessions: vec![next.clone(), first.sessions[0].clone()],
        seat: Seat::Held {
            name: next.name,
            dir: next.dir,
        },
    };
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &first, &effects);
    let _ = worker.cycle(BASE_TIME + 600, &first, &effects);
    assert_eq!(effects.deliveries().len(), 1);
    drop(worker);
    let mut worker = open(&scratch, &gateway, BASE_TIME + 660);
    let _ = worker.cycle(BASE_TIME + 660, &changed, &effects);
    let _ = worker.cycle(BASE_TIME + 720, &changed, &effects);
    let _ = worker.cycle(BASE_TIME + 780, &changed, &effects);
    let expected = Delivery {
        target: pinned(&scratch),
        text: ROW.to_owned(),
        id: LOCAL_ID.to_owned(),
    };
    assert_eq!(effects.deliveries(), vec![expected; 3]);
    assert_eq!(
        halt(&scratch.state).reach.expect("outage").local,
        Local::Uncertain
    );
}

#[test]
fn unconfirmed_and_replayed_without_proof_are_final() {
    for (tag, result) in [
        (
            "unconfirmed",
            Submitted::Unconfirmed {
                id: LOCAL_ID.to_owned(),
                seat: "lead".to_owned(),
            },
        ),
        (
            "replayed",
            Submitted::Replayed {
                id: LOCAL_ID.to_owned(),
                seat: "lead".to_owned(),
            },
        ),
    ] {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(profiles(), (0..4).map(|_| down()).collect(), vec![]);
        let effects = LocalEffects::new(&scratch, vec![result]);
        let world = FakeWorld::with_orch(&scratch.root);
        let mut worker = open(&scratch, &gateway, BASE_TIME);
        let _ = worker.cycle(BASE_TIME, &world, &effects);
        let _ = worker.cycle(BASE_TIME + 600, &world, &effects);
        assert_eq!(
            halt(&scratch.state).reach.expect("outage").local,
            Local::Uncertain
        );
        drop(worker);
        let mut worker = open(&scratch, &gateway, BASE_TIME + 660);
        let _ = worker.cycle(BASE_TIME + 660, &world, &effects);
        assert_eq!(effects.deliveries().len(), 1);
    }
}

#[test]
fn reopening_reserved_permits_one_input_but_delivering_requires_proof() {
    let cases = [
        ("reserved", true, Ok(false), Local::Done, 1),
        ("delivering-proven", false, Ok(true), Local::Done, 0),
        ("delivering-missing", false, Ok(false), Local::Uncertain, 0),
    ];
    for (tag, reserved, proof, settlement, deliveries) in cases {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(profiles(), vec![down(), down()], vec![]);
        let effects = LocalEffects::new(&scratch, vec![]);
        effects.set_proof(proof);
        let world = FakeWorld::with_orch(&scratch.root);
        drop(open(&scratch, &gateway, BASE_TIME));
        let target = pinned(&scratch);
        let id = LOCAL_ID.to_owned();
        let phase = if reserved {
            Local::Reserved {
                id,
                target,
                attempt: 1,
            }
        } else {
            Local::Delivering {
                id,
                target,
                attempt: 1,
            }
        };
        seed_reach(&scratch, phase);
        let mut reopened = open(&scratch, &gateway, BASE_TIME + 600);
        let _ = reopened.cycle(BASE_TIME + 600, &world, &effects);
        assert_eq!(
            halt(&scratch.state).reach.expect("outage").local,
            settlement
        );
        let _ = reopened.cycle(BASE_TIME + 660, &world, &effects);
        assert_eq!(effects.deliveries().len(), deliveries);
    }
}

#[test]
fn unreadable_delivery_proof_stays_pending_and_rechecks_after_reopen() {
    let scratch = Scratch::new("reach-unreadable");
    let gateway = FakeGateway::by_tool(profiles(), vec![down(), down()], vec![]);
    let effects = LocalEffects::new(&scratch, vec![]);
    effects.set_proof(Err(Unreadable));
    let world = FakeWorld::with_orch(&scratch.root);
    drop(open(&scratch, &gateway, BASE_TIME));
    let phase = Local::Delivering {
        id: LOCAL_ID.to_owned(),
        target: pinned(&scratch),
        attempt: 1,
    };
    seed_reach(&scratch, phase.clone());
    let mut worker = open(&scratch, &gateway, BASE_TIME + 600);
    let _ = worker.cycle(BASE_TIME + 600, &world, &effects);
    assert_eq!(halt(&scratch.state).reach.expect("outage").local, phase);
    drop(worker);

    effects.set_proof(Ok(true));
    let mut worker = open(&scratch, &gateway, BASE_TIME + 660);
    let _ = worker.cycle(BASE_TIME + 660, &world, &effects);
    assert_eq!(
        halt(&scratch.state).reach.expect("outage").local,
        Local::Done
    );
    assert!(effects.deliveries().is_empty());
}

#[test]
fn recovery_does_not_deliver_a_late_reserved_row_or_retry_delivering() {
    for (tag, reserved, proof, outcome) in [
        ("close-reserved", true, Ok(false), LocalOutcome::Undelivered),
        (
            "close-delivering",
            false,
            Err(Unreadable),
            LocalOutcome::Uncertain,
        ),
    ] {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(
            profiles(),
            vec![reply_list(vec![], false, None)],
            vec![reply_send("catchup")],
        );
        let effects = LocalEffects::new(&scratch, vec![]);
        effects.set_proof(proof);
        let world = FakeWorld::with_orch(&scratch.root);
        drop(open(&scratch, &gateway, BASE_TIME));
        let target = pinned(&scratch);
        let id = LOCAL_ID.to_owned();
        let phase = if reserved {
            Local::Reserved {
                id,
                target,
                attempt: 1,
            }
        } else {
            Local::Delivering {
                id,
                target,
                attempt: 1,
            }
        };
        seed_reach(&scratch, phase);
        let mut worker = open(&scratch, &gateway, BASE_TIME + 700);
        let cycle = worker.cycle(BASE_TIME + 700, &world, &effects);
        assert!(cycle.notices.contains(&Notice::OutageDelivery(outcome)));
        assert_eq!(worker.status().reach, None);
        assert!(effects.deliveries().is_empty());
        assert_eq!(gateway.sent_bodies().len(), 1);
    }
}

#[test]
fn halt_old_golden_four_canonical_shapes_and_recorded_reach_views() {
    const GOLDEN: &str = concat!(
        r#"{"halts":[{"kind":"auth","at":1767225600,"checked":1767225600}],"not_before":null,"streaks":[{"class":"slow","start":1767225600,"told":false}],"told":["stale","held:abcdefgh-b"],"episode_seq":1,"episodes":[{"key":"nonplain#1","open":true,"post":{"state":"owed","text":"plain text only","nonces":[],"invalid":0}}],"growth_step":0}"#,
        "\n"
    );
    let old = parse_halt(GOLDEN).expect("old canonical shape");
    assert_eq!(render_halt(&old), GOLDEN);
    assert_eq!(old.reach, None);
    assert_eq!(old.last_ok, None);
    let scratch = Scratch::new("reach-shapes");
    fs::create_dir_all(&scratch.state).expect("state");
    assert_eq!(read_reach(&scratch.state), ReachView::Unknown);
    let mut shapes = Vec::new();
    for last_ok in [None, Some(BASE_TIME - 60)] {
        for reach in [
            None,
            Some(Reach {
                start: BASE_TIME,
                told_local: false,
                local: Local::None,
            }),
        ] {
            let state = HaltState {
                last_ok,
                reach: reach.clone(),
                ..old.clone()
            };
            let text = render_halt(&state);
            assert_eq!(parse_halt(&text), Some(state));
            assert!(!shapes.contains(&text), "four different canonical shapes");
            shapes.push(text.clone());
            fs::write(scratch.state.join("halt"), text).expect("halt");
            let expected = match (last_ok, reach) {
                (None, None) => "reach: unknown",
                (Some(_), None) => "reach: ok (last ok 11:59Z)",
                (None, Some(_)) => "reach: unreachable since 12:00Z (last ok never)",
                (Some(_), Some(_)) => "reach: unreachable since 12:00Z (last ok 11:59Z)",
            };
            assert_eq!(reach_line(&read_reach(&scratch.state)), expected);
        }
    }
    fs::write(scratch.state.join("halt"), b"broken\n").expect("damage");
    assert_eq!(reach_line(&read_reach(&scratch.state)), "reach: unknown");
}

#[test]
fn a_success_without_an_outage_updates_last_ok_but_owes_no_episode() {
    let scratch = Scratch::new("reach-ok");
    let gateway = FakeGateway::by_tool(profiles(), vec![reply_list(vec![], false, None)], vec![]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME + 120, &world, &effects);
    assert_eq!(worker.status().last_ok, Some(BASE_TIME + 120));
    assert_eq!(worker.status().reach, None);
    assert!(halt(&scratch.state).episodes.is_empty());
    assert!(gateway.sent_bodies().is_empty());
    drop(worker);
    assert_eq!(
        read_reach(&scratch.state),
        ReachView::Ok {
            last_ok: BASE_TIME + 120
        }
    );
}

fn append_row(dir: &Path, time: i64, text: &str) {
    let line = crate::tracked::chat_line_for(
        crate::time::Timestamp::from_epoch(time),
        "lead",
        "main",
        "",
        text,
    );
    crate::store::open(dir)
        .append_event(&line)
        .expect("append chat row");
}

fn journal_send(actor: &str, action: &str, sid: &str) -> String {
    crate::tracked::event_line(&crate::tracked::EventFields {
        ts: crate::time::Timestamp::from_epoch(BASE_TIME + 600),
        actor,
        action,
        target: "lead",
        reference: LOCAL_ID,
        actor_slot: "",
        actor_session: "",
        target_slot: "main",
        target_session: "orch",
        actor_session_id: "",
        target_session_id: sid,
        target_server: "",
        target_pane: "",
        target_session_uuid: sid,
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: ROW,
        body_file: "",
    })
}

fn plant_orch_meta(dir: &Path) {
    fs::create_dir_all(dir).expect("orch dir");
    fs::write(dir.join("meta"), format!("schema=2\nsession=orch\nsession_id={ORCH_SID}\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\nlaunch_id.main=fixture-launch\nmeta_agent=true\n")).expect("session meta");
}

#[test]
fn live_journal_proof_matches_actor_action_ref_and_incarnation_and_both_bridges_skip_row() {
    let scratch = Scratch::new("reach-proof");
    let gateway = FakeGateway::by_tool(profiles(), vec![], vec![]);
    let settings = scratch.load_settings_for(&gateway.endpoint, &[FAKE_ACCOUNT]);
    let target = pinned(&scratch);
    plant_orch_meta(&target.session_dir);
    let journal = target.session_dir.join("events.jsonl");
    let effects = crate::teams::Live::new(
        scratch.root.clone(),
        scratch.home.clone(),
        scratch.config_path(),
    );
    for (actor, action, sid) in [
        ("console", "send", ORCH_SID),
        ("teams", "ask", ORCH_SID),
        ("teams", "send", OTHER_SID),
    ] {
        fs::write(&journal, journal_send(actor, action, sid)).expect("plant wrong proof");
        assert_eq!(effects.notified(&target, LOCAL_ID), Ok(false));
    }
    let line = journal_send("teams", "send", ORCH_SID);
    fs::write(&journal, &line).expect("plant true proof");
    assert_eq!(effects.notified(&target, LOCAL_ID), Ok(true));
    assert_eq!(
        effects.notified(&target, "0199c0de-7777-4890-abcd-ef0123456789"),
        Ok(false)
    );

    let telegram = crate::telegram::Outbound::new(&target.session_dir, "orch");
    assert!(matches!(
        telegram.wanted(line.as_bytes()),
        crate::telegram::Wanted::Skip
    ));
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let mut pumps =
        crate::teams::Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("pumps");
    let world = FakeWorld::with_orch(&scratch.root);
    let pass = pumps.pass(&mut worker, BASE_TIME + 601, &world, &scratch.config_path());
    assert_eq!(pass.delivered, 0);
    assert!(pass.skipped >= 1);
    assert!(gateway.sent_bodies().is_empty());
}

#[test]
fn connectivity_failure_inside_outbound_pass_blocks_next_rows_until_non_send_proof() {
    let scratch = Scratch::new("reach-pass");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![reply_list(vec![], false, None)],
        vec![down(), reply_send("second-row-after-proof")],
    );
    let settings = scratch.load_settings_for(&gateway.endpoint, &[FAKE_ACCOUNT]);
    let world = FakeWorld::with_orch(&scratch.root);
    let dir = &world.sessions[0].dir;
    plant_orch_meta(dir);
    append_row(dir, BASE_TIME, "first row");
    append_row(dir, BASE_TIME + 1, "second row");
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let mut pumps =
        crate::teams::Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("pumps");
    let _ = pumps.pass(&mut worker, BASE_TIME + 2, &world, &scratch.config_path());
    assert!(worker.sends_held());
    assert_eq!(worker.status().reach, Some(BASE_TIME + 2));
    assert_eq!(gateway.sent_bodies().len(), 1);
    let _ = pumps.pass(&mut worker, BASE_TIME + 3, &world, &scratch.config_path());
    assert_eq!(
        gateway.sent_bodies().len(),
        1,
        "another outbound pass cannot serve as recovery proof"
    );
    let nonce = extract_nonce(&gateway.sent_bodies()[0]).expect("first row nonce");
    gateway.push_list(reply_list(
        vec![root_item(
            "proof-first-row",
            BASE_TIME + 4,
            FAKE_ACCOUNT,
            &format!("[ae {nonce}] first row"),
        )],
        false,
        None,
    ));
    let effects = FakeEffects::new();
    let _ = worker.cycle(BASE_TIME + 4, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert!(!worker.sends_held());
    for _ in 0..3 {
        let _ = pumps.pass(&mut worker, BASE_TIME + 6, &world, &scratch.config_path());
    }
    let bodies = gateway.sent_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].contains("second row"));
    assert_eq!(worker.status().last_ok, Some(BASE_TIME + 6));
}

#[test]
fn revived_worker_horizon_disposes_roots_before_start_minus_ten_minutes() {
    let scratch = Scratch::new("reach-horizon");
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![reply_list(
            vec![
                root_item(
                    "just-before-horizon",
                    BASE_TIME + 599,
                    FAKE_ACCOUNT,
                    "stale fixture",
                ),
                root_item(
                    "at-horizon",
                    BASE_TIME + 600,
                    FAKE_ACCOUNT,
                    "eligible fixture",
                ),
            ],
            false,
            None,
        )],
        vec![],
    );
    drop(open(&scratch, &gateway, BASE_TIME));
    let mut revived = open(&scratch, &gateway, BASE_TIME + 1200);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let result = revived.cycle(BASE_TIME + 1200, &world, &effects);
    assert_eq!(result.asked, 1);
    assert_eq!(effects.asks()[0].text, "eligible fixture");
    assert_eq!(
        result
            .notices
            .iter()
            .filter(|n| **n == Notice::Stale)
            .count(),
        1
    );
    assert!(scratch.stale_text().contains("just-before-horizon"));
}

#[test]
fn failed_durable_scan_write_kills_worker_and_prevents_further_calls() {
    let scratch = Scratch::new("reach-dead-write");
    let state = scratch.state.clone();
    let gateway = FakeGateway::by_tool(
        profiles(),
        vec![ScriptedReply::WithHook {
            hook: Box::new(move || {
                fs::create_dir(state.join("scan")).expect("block atomic scan publication");
            }),
            reply: Box::new(reply_list(vec![], false, None)),
        }],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let _ = worker.cycle(BASE_TIME, &world, &effects);
    assert!(worker.is_dead());
    let calls = gateway.requests().len();
    let _ = worker.cycle(BASE_TIME + 60, &world, &effects);
    assert_eq!(gateway.requests().len(), calls);
}
