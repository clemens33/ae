//! Waiting decisions use typed receipts and the Send-order recovery contract.
#![allow(
    clippy::unwrap_used,
    reason = "fixture and positive-control failures stop the test"
)]

use std::time::{Duration, Instant};

use super::submit::{Outcome, read_back};
use super::waiting::{
    Admission, Attempt, Begin, Close, Commit, Effect, Fallback, IdMint, Key, Next, Quit,
    RecordProof, Row, Send, Settled, Standing, Waiting, record_text, settle,
};
use crate::deliver::Stage;
use crate::events::Event;
use crate::inventory::ServerId;
use crate::store::Claim;
use crate::tmux::SessionIdentity;
use crate::tracked::{Bound, Failed, Fault, Refused, WaitClass};

const SEAT: &str = "lead";

fn key(name: &str) -> Key {
    Key {
        session: "a2395b14-00f0-4776-943d-f641757fc51f".into(),
        slot: format!("slot-{name}"),
        name: name.into(),
    }
}

fn send(id: &str, name: &str) -> Send {
    let target = key(name);
    Send {
        id: id.into(),
        seat: name.into(),
        text: format!("words of {id}"),
        bound: Bound {
            server: ServerId::Ambient,
            session: SessionIdentity {
                id: "$4".into(),
                created: "123".into(),
            },
            pane: "%2".into(),
            slot: target.slot.clone(),
            name: target.name.clone(),
            launch: "original-launch".into(),
        },
        key: target,
        claim: None,
        supersedes: Vec::new(),
    }
}

fn accept(waiting: &mut Waiting, send: Send, now: Instant) -> String {
    let ticket = waiting
        .reserve(record_text(&send.seat, &send.text).len())
        .unwrap();
    waiting.accept(ticket, send, now, 20, 7)
}

fn publish(waiting: &mut Waiting, record: &str) -> Commit {
    waiting.commit(
        record,
        Ok(RecordProof {
            record: record.into(),
        }),
    )
}

fn queue(waiting: &mut Waiting, send: Send, now: Instant) -> String {
    let record = accept(waiting, send, now);
    assert!(matches!(publish(waiting, &record), Commit::Queued));
    record
}

fn next_is(waiting: &mut Waiting, now: Instant, record: &str) {
    assert!(matches!(waiting.next(now), Next::Attempt(found) if found == record));
}

fn row(waiting: &Waiting, id: &str) -> String {
    waiting
        .rows()
        .into_iter()
        .find(|row| row.id == id)
        .unwrap()
        .words
}

fn failure(wait: Option<WaitClass>, refused: Option<Refused>) -> Failed {
    Failed {
        fault: Fault::Reached,
        said: "launch stamp differs\nextra diagnostic".into(),
        wait,
        refused,
    }
}

/// A line for a seat whose tool is gone says what it waits for, in every row
/// of that seat; any other wait says nothing of a relaunch.
#[test]
fn a_line_for_a_dead_seat_says_that_it_waits_for_its_relaunch() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("A", SEAT), now);
    queue(&mut waiting, send("B", SEAT), now);
    waiting.hold(&first, WaitClass::NotRunning, now);
    for (id, ahead) in [("A", 0), ("B", 1)] {
        let want = format!("queued ({ahead} ahead, waiting: not-running) — waits for relaunch");
        assert_eq!(row(&waiting, id), want);
    }
    waiting.hold(&first, WaitClass::Busy, now);
    assert_eq!(row(&waiting, "A"), "queued (0 ahead, waiting: busy)");
}

#[test]
fn a_typed_pre_input_cause_is_required_to_rearm_or_fail_without_a_row() {
    fn decide(admission: Admission, before: Option<&str>, failed: Option<&Failed>) -> Settled {
        settle(
            &Attempt {
                admission,
                row: Row::Absent,
                before,
                failed,
            },
            SEAT,
        )
    }
    for class in [WaitClass::Lock, WaitClass::NotRunning, WaitClass::Dialog] {
        let typed = failure(Some(class), None);
        assert_eq!(
            decide(Admission::Admitted, None, Some(&typed)),
            Settled::Rearm(class)
        );
    }
    assert_eq!(
        decide(Admission::Held, None, None),
        Settled::Rearm(WaitClass::Held)
    );
    assert_eq!(
        decide(Admission::CapFull, None, None),
        Settled::Rearm(WaitClass::CapFull)
    );
    assert_eq!(
        decide(Admission::Refused("pair changed".into()), None, None),
        Settled::Failed("pair changed".into())
    );
    assert_eq!(
        decide(Admission::Admitted, Some("route refused"), None),
        Settled::Failed("route refused".into())
    );
    let no_key = failure(
        None,
        Some(Refused {
            stage: Stage::BeforeInput,
            changed: false,
        }),
    );
    assert!(
        matches!(decide(Admission::Admitted, None, Some(&no_key)), Settled::Failed(why) if why.starts_with("launch stamp differs") && !why.contains("changed while waiting"))
    );
    let unproved_notice = failure(None, None);
    assert!(matches!(
        decide(Admission::Admitted, None, Some(&unproved_notice)),
        Settled::Unknown(_)
    ));
    assert!(matches!(
        decide(Admission::Admitted, None, None),
        Settled::Unknown(_)
    ));
}

#[test]
fn proven_change_before_input_returns_words_after_input_the_row_controls_retry() {
    for stage in [Stage::BeforeInput, Stage::Pasted, Stage::Entered] {
        let changed = failure(
            None,
            Some(Refused {
                stage,
                changed: true,
            }),
        );
        for (row, label) in [
            (Row::Absent, "absent"),
            (Row::Verified, "verified"),
            (Row::Unconfirmed, "unconfirmed"),
        ] {
            let decision = settle(
                &Attempt {
                    admission: Admission::Admitted,
                    row,
                    before: None,
                    failed: Some(&changed),
                },
                SEAT,
            );
            match (stage, label) {
                (_, "verified") => assert_eq!(decision, Settled::Sent),
                (_, "unconfirmed") => assert_eq!(decision, Settled::Uncertain),
                (Stage::BeforeInput, "absent") => assert!(
                    matches!(decision, Settled::Failed(why) if why.contains("lead changed while waiting") && why.contains("launch stamp differs") && !why.contains("extra diagnostic"))
                ),
                _ => assert!(matches!(decision, Settled::Unknown(_))),
            }
        }
    }
    for (outcome, want) in [
        (
            Outcome::Sent("id".into(), Some("cleanup failed".into())),
            Some(Settled::Sent),
        ),
        (Outcome::Uncertain("id".into()), Some(Settled::Uncertain)),
        (Outcome::NotDelivered("id".into()), None),
        (Outcome::Unknown("id".into(), "append failed".into()), None),
    ] {
        let row = Row::of(&outcome);
        let settled = settle(
            &Attempt {
                admission: Admission::Admitted,
                row,
                before: None,
                failed: None,
            },
            SEAT,
        );
        match want {
            Some(known) => assert_eq!(settled, known),
            None => assert!(matches!(settled, Settled::Unknown(_))),
        }
    }
}

#[test]
fn publication_order_cannot_overtake_send_order_or_block_another_key() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let stalled = accept(&mut waiting, send("A", SEAT), now);
    let behind = queue(&mut waiting, send("B", SEAT), now);
    let independent = queue(&mut waiting, send("C", "other"), now);
    assert_eq!(row(&waiting, "A"), "queuing…");
    assert_eq!(row(&waiting, "B"), "queued (1 ahead, waiting: ready)");
    assert_eq!(
        waiting.direct_allowed(&key(SEAT)).unwrap_err(),
        "not sent: earlier messages to lead wait; /close them first"
    );
    assert!(waiting.direct_allowed(&key("free")).is_ok());
    assert!(waiting.begin(&stalled).is_err());
    assert!(waiting.begin(&behind).is_err());
    next_is(&mut waiting, now, &independent);
    waiting.begin(&independent).unwrap();
    assert_eq!(
        waiting.settle(&independent, Settled::Sent, now),
        vec![Effect::Delete(independent)]
    );
    assert!(matches!(waiting.next(now), Next::Idle));
    assert!(matches!(publish(&mut waiting, &stalled), Commit::Queued));
    next_is(&mut waiting, now, &stalled);
    waiting.begin(&stalled).unwrap();
    assert!(
        matches!(waiting.close(Some("A")), Close::Refused(why) if why == "being delivered now")
    );
    assert!(waiting.begin(&behind).is_err());
    assert_eq!(
        waiting.settle(&stalled, Settled::Sent, now),
        vec![Effect::Delete(stalled)]
    );
    next_is(&mut waiting, now, &behind);
}

#[test]
fn a_failed_head_returns_its_key_in_send_order_and_keeps_each_record() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("A", SEAT), now);
    let second = queue(&mut waiting, send("B", SEAT), now);
    let third = queue(&mut waiting, send("C", "other"), now);
    waiting.begin(&first).unwrap();
    let effects = waiting.settle(
        &first,
        Settled::Failed("lead changed while waiting (pane)".into()),
        now,
    );
    assert_eq!(
        effects,
        vec![
            Effect::Return {
                id: "A".into(),
                text: "words of A".into(),
                why: "lead changed while waiting (pane)".into(),
                keep: Some(first),
                claim: None
            },
            Effect::Return {
                id: "B".into(),
                text: "words of B".into(),
                why: "not sent: an earlier message to lead failed".into(),
                keep: Some(second),
                claim: None
            },
        ]
    );
    assert!(waiting.direct_allowed(&key(SEAT)).is_ok());
    next_is(&mut waiting, now, &third);
}

#[test]
fn a_paused_head_blocks_direct_and_queued_sends_until_the_owner_resolves_it() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("A", SEAT), now);
    let second = queue(&mut waiting, send("B", SEAT), now);
    let third = queue(&mut waiting, send("C", "other"), now);
    waiting.begin(&first).unwrap();
    assert!(
        waiting
            .settle(&first, Settled::Unknown("missing ask row".into()), now)
            .is_empty()
    );
    assert_eq!(
        row(&waiting, "A"),
        "paused: the message before may have landed (unknown) — check lead; /close A or /retry A"
    );
    assert_eq!(row(&waiting, "B"), "queued (1 ahead, waiting: paused)");
    assert!(waiting.direct_allowed(&key(SEAT)).is_err());
    next_is(&mut waiting, now, &third);
    waiting.begin(&third).unwrap();
    assert!(matches!(waiting.next(now), Next::Idle));
    assert_eq!(
        waiting.retry("A").unwrap(),
        "/retry may paste a second copy if the first landed — Enter confirms, Esc keeps it paused"
    );
    assert!(waiting.begin(&first).is_err());
    waiting.confirm("A", false).unwrap();
    assert!(matches!(waiting.next(now), Next::Idle));
    waiting.retry("A").unwrap();
    waiting.confirm("A", true).unwrap();
    next_is(&mut waiting, now, &first);
    waiting.begin(&first).unwrap();
    assert!(waiting.settle(&first, Settled::Uncertain, now).is_empty());
    assert_eq!(
        waiting.retry("A").unwrap_err(),
        "an ask row for A exists; if it did not arrive, send it again as a new message"
    );
    assert!(
        matches!(waiting.close(None), Close::Withdrawn(effects) if effects.contains(&Effect::Delete(first)) && effects.iter().any(|effect| matches!(effect, Effect::Return { id, text, keep: None, .. } if id == "A" && text == "words of A")))
    );
    next_is(&mut waiting, now, &second);
}

#[test]
fn each_key_gets_a_pass_and_typed_failure_backs_off_until_its_budget_ends() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("A", SEAT), now);
    let second = queue(&mut waiting, send("B", SEAT), now);
    let other = queue(&mut waiting, send("C", "other"), now);
    next_is(&mut waiting, now, &first);
    waiting.begin(&first).unwrap();
    next_is(&mut waiting, now, &other);
    waiting.begin(&other).unwrap();
    waiting.settle(&other, Settled::Sent, now);
    let mut instant = now;
    for attempt in 1..=20 {
        assert!(
            waiting
                .settle(&first, Settled::Rearm(WaitClass::Lock), instant)
                .is_empty()
        );
        assert_eq!(row(&waiting, "A"), "queued (0 ahead, waiting: lock)");
        let gap = Duration::from_secs(match attempt {
            1 => 2,
            2 => 4,
            _ => 8,
        });
        if attempt < 20 {
            assert!(matches!(
                waiting.next(instant + gap - Duration::from_millis(1)),
                Next::Idle
            ));
            instant += gap;
            next_is(&mut waiting, instant, &first);
            waiting.begin(&first).unwrap();
        } else {
            instant += gap;
            assert!(
                matches!(waiting.next(instant), Next::Expired(effects) if effects.iter().any(|effect| matches!(effect, Effect::Return { id, why, keep: Some(record), .. } if id == "A" && why == "failed: lead changed state under delivery 20 times" && record == &first)) && effects.iter().any(|effect| matches!(effect, Effect::Return { id, keep: Some(record), .. } if id == "B" && record == &second)))
            );
        }
    }
    assert!(matches!(waiting.next(instant), Next::Idle));
}

#[test]
fn a_waiting_head_expires_at_thirty_minutes_with_its_last_typed_reason() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let record = queue(&mut waiting, send("A", SEAT), now);
    waiting.begin(&record).unwrap();
    waiting.settle(&record, Settled::Rearm(WaitClass::Attention), now);
    let expiry = now + Duration::from_mins(30);
    next_is(&mut waiting, expiry - Duration::from_millis(1), &record);
    assert!(
        matches!(waiting.next(expiry), Next::Expired(effects) if effects == vec![Effect::Return { id: "A".into(), text: "words of A".into(), why: "failed: expired after 30 min — lead stayed attention".into(), keep: Some(record), claim: None }])
    );
}

#[test]
fn the_caps_count_the_record_prefix_utf8_bytes_and_unacked_reservations() {
    let over = record_text("routed", &"é".repeat(32_765));
    assert_eq!(over.len(), 65_538);
    let mut waiting = Waiting::new();
    assert!(
        matches!(waiting.reserve(over.len()), Err(why) if why == "not queued: the line is over 64 KiB")
    );
    let held = (0..16)
        .map(|_| waiting.reserve(65_536).unwrap())
        .collect::<Vec<_>>();
    assert!(matches!(waiting.reserve(1), Err(why) if why == "not queued: 1 MiB of messages wait"));
    assert_eq!(held.len(), 16);
    let mut waiting = Waiting::new();
    let held = (0..50)
        .map(|_| waiting.reserve(16).unwrap())
        .collect::<Vec<_>>();
    assert!(matches!(waiting.reserve(16), Err(why) if why == "not queued: 50 messages wait"));
    assert_eq!(held.len(), 50);
}

#[test]
fn stopping_seals_ack_and_attempt_start_and_quit_distinguishes_the_two_clocks() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let inflight = queue(&mut waiting, send("A", SEAT), now);
    waiting.begin(&inflight).unwrap();
    let ready = queue(&mut waiting, send("B", "other"), now);
    let handoff = accept(&mut waiting, send("C", "routed"), now);
    next_is(&mut waiting, now, &ready);
    waiting.stop();
    assert!(matches!(waiting.reserve(1), Err(why) if why == "not queued: ae is quitting"));
    assert!(waiting.begin(&ready).is_err());
    assert!(matches!(waiting.next(now), Next::Idle));
    assert!(matches!(waiting.quit(false, false), Quit::Wait(2)));
    assert!(matches!(waiting.quit(false, true), Quit::NotQuitting(1)));
    assert!(matches!(waiting.quit(true, true), Quit::Wait(1)));
    assert!(matches!(publish(&mut waiting, &handoff), Commit::Kept));
    assert!(waiting.begin(&handoff).is_err());
    assert!(matches!(waiting.quit(true, false), Quit::Wait(1)));
    assert!(matches!(waiting.quit(true, true), Quit::Exit));
    let mut idle = Waiting::new();
    idle.stop();
    assert!(matches!(idle.quit(false, false), Quit::Exit));
}

#[test]
fn the_second_quit_fallback_keeps_each_unsaved_line_and_the_existing_composer() {
    let mut waiting = Waiting::new();
    let now = Instant::now();
    let routed = accept(&mut waiting, send("X", "routed"), now);
    assert!(
        matches!(waiting.commit(&routed, Err("disk full".into())), Commit::Unsaved(why) if why.contains("disk full"))
    );
    assert!(matches!(waiting.fallback(false), Fallback::StayOpen(1)));
    assert!(
        matches!(waiting.fallback(true), Fallback::One { record, line } if record == routed && line == "@routed words of X")
    );
    let another = accept(&mut waiting, send("Y", "other"), now);
    assert!(matches!(
        waiting.commit(&another, Err("disk full".into())),
        Commit::Unsaved(_)
    ));
    waiting.stop();
    assert!(matches!(waiting.fallback(false), Fallback::StayOpen(2)));
    assert!(matches!(waiting.fallback(true), Fallback::StayOpen(2)));
    assert!(matches!(waiting.quit(true, true), Quit::Wait(2)));
}

#[test]
fn verified_send_consumes_only_its_attached_claim_and_superseded_records() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let claim = Claim {
        record: "composer-record".into(),
        generation: 1,
        bytes: b"@lead restored".to_vec(),
    };
    let mut restored = send("restored", SEAT);
    restored.claim = Some(claim.clone());
    restored.supersedes.push("failed-item".into());
    let restored = queue(&mut waiting, restored, now);
    let unrelated = queue(&mut waiting, send("unrelated", "other"), now);
    waiting.begin(&unrelated).unwrap();
    assert_eq!(
        waiting.settle(&unrelated, Settled::Sent, now),
        vec![Effect::Delete(unrelated)]
    );
    waiting.begin(&restored).unwrap();
    assert!(
        waiting
            .settle(&restored, Settled::Unknown("unproved".into()), now)
            .is_empty()
    );
    waiting.retry("restored").unwrap();
    waiting.confirm("restored", true).unwrap();
    waiting.begin(&restored).unwrap();
    let effects = waiting.settle(&restored, Settled::Sent, now);
    assert_eq!(effects.len(), 3);
    for expected in [
        Effect::Delete(restored),
        Effect::Delete("failed-item".into()),
        Effect::Consume(claim),
    ] {
        assert!(
            effects.contains(&expected),
            "missing {expected:?} in {effects:?}"
        );
    }
}

#[test]
fn item_ids_sort_by_send_order_within_equal_ticks_and_a_backwards_clock_step() {
    let mut mint = IdMint::default();
    let ids =
        [(100, u64::MAX), (100, 1), (99, 0), (101, 0)].map(|(ms, entropy)| mint.next(ms, entropy));
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
    for id in &ids {
        assert!(crate::archive::is_canonical_uuid(id), "{id}");
        assert_eq!(id.as_bytes()[14], b'7', "{id}");
        assert!(b"89ab".contains(&id.as_bytes()[19]), "{id}");
    }
    assert!(ids[0].starts_with("00000000-0064-7"), "{:?}", ids[0]);
    assert!(ids[2].starts_with("00000000-0064-7"), "{:?}", ids[2]);
    assert!(ids[3].starts_with("00000000-0065-7"), "{:?}", ids[3]);
}

#[test]
fn a_journaled_ask_row_prevents_automatic_retry_even_when_its_submit_is_unproved() {
    for (fields, want) in [
        (
            r#""action":"ask","summary":"the line""#,
            Some(Settled::Sent),
        ),
        (
            r#""action":"ask","summary":"[unconfirmed] the line""#,
            Some(Settled::Uncertain),
        ),
        (
            r#""action":"ask","summary":"the line","unverifiable":"capture unreadable""#,
            Some(Settled::Uncertain),
        ),
        (
            r#""action":"delivery-abandoned","summary":"notice proof failed""#,
            None,
        ),
    ] {
        let event = Event::parse_line(&format!(
            r#"{{"ts":"2026-12-10T12:00:00Z","actor":"console:local","ref":"item",{fields}}}"#
        ))
        .unwrap();
        let row = Row::of(&read_back(&[event], "item", "outer I/O failed"));
        let decision = settle(
            &Attempt {
                admission: Admission::Admitted,
                row,
                before: None,
                failed: None,
            },
            SEAT,
        );
        if let Some(expected) = want {
            assert_eq!(decision, expected, "{fields}");
        } else {
            assert!(matches!(decision, Settled::Unknown(_)), "{fields}");
        }
    }
}

#[test]
fn completing_a_lane_leaves_the_next_ready_seat_in_turn() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("A", SEAT), now);
    let second = queue(&mut waiting, send("B", "other"), now);
    let third = queue(&mut waiting, send("C", "third"), now);

    next_is(&mut waiting, now, &first);
    waiting.begin(&first).unwrap();
    waiting.settle(&first, Settled::Sent, now);

    next_is(&mut waiting, now, &second);
    waiting.begin(&second).unwrap();
    waiting.settle(&second, Settled::Sent, now);
    next_is(&mut waiting, now, &third);
}

#[test]
fn a_new_lane_waits_behind_the_ready_seat_after_a_wrap() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let first = queue(&mut waiting, send("B1", SEAT), now);
    let second = queue(&mut waiting, send("B2", SEAT), now);
    let other = queue(&mut waiting, send("C1", "other"), now);

    next_is(&mut waiting, now, &first);
    waiting.begin(&first).unwrap();
    waiting.settle(&first, Settled::Sent, now);

    next_is(&mut waiting, now, &other);
    waiting.begin(&other).unwrap();
    waiting.settle(&other, Settled::Sent, now);

    let new = queue(&mut waiting, send("C2", "other"), now);
    next_is(&mut waiting, now, &second);
    waiting.begin(&second).unwrap();
    waiting.settle(&second, Settled::Sent, now);
    next_is(&mut waiting, now, &new);
}

fn deadline_returns(effects: &[Effect], expected: &[(&str, &str)]) {
    assert_eq!(effects.len(), expected.len(), "{effects:?}");
    for (effect, (expected_id, record)) in effects.iter().zip(expected) {
        let Effect::Return {
            id,
            text,
            why,
            keep,
            claim,
        } = effect
        else {
            panic!("expected a draft back: {effect:?}");
        };
        assert_eq!(id.as_str(), *expected_id);
        assert_eq!(text, &format!("words of {expected_id}"));
        assert_eq!(keep.as_deref(), Some(*record));
        assert!(claim.is_none());
        assert!(
            why.contains("expired") && why.contains("30 min"),
            "expected the draft's deadline reason: {why}"
        );
    }
}

#[test]
fn overdue_web_drafts_return_in_send_order_before_an_independent_lane_carries() {
    let retry = Instant::now();
    let mut waiting = Waiting::with_item_expiry();
    let a = queue(&mut waiting, send("A", SEAT), retry);
    let b = queue(
        &mut waiting,
        send("B", "peer"),
        retry + Duration::from_mins(1),
    );
    let c = queue(
        &mut waiting,
        send("C", SEAT),
        retry + Duration::from_mins(2),
    );
    let live = queue(
        &mut waiting,
        send("D", "peer"),
        retry + Duration::from_mins(10),
    );
    let now = retry + Duration::from_mins(32);

    let effects = waiting.overdue(now);
    deadline_returns(&effects, &[("A", &a), ("B", &b), ("C", &c)]);
    assert!(matches!(waiting.next(retry), Next::Attempt(record) if record == live));
    assert!(matches!(waiting.begin_at(&live, now), Begin::Started));
    waiting.settle(&live, Settled::Sent, retry);
    assert!(matches!(waiting.next(retry), Next::Idle));
}

#[test]
fn web_custody_starts_before_the_deadline_and_refuses_at_the_deadline() {
    let retry = Instant::now();
    let deadline = retry + Duration::from_mins(30);
    let before = deadline - Duration::from_millis(1);
    for now in [before, deadline] {
        let mut waiting = Waiting::with_item_expiry();
        let a = queue(&mut waiting, send("A", SEAT), retry);
        assert!(waiting.overdue(before).is_empty());
        next_is(&mut waiting, retry, &a);
        if now == before {
            assert!(matches!(waiting.begin_at(&a, now), Begin::Started));
            assert_eq!(waiting.standing("A"), Some(Standing::Sending));
            assert!(waiting.overdue(deadline).is_empty());
            assert!(matches!(waiting.next(retry), Next::Idle));
        } else {
            let Begin::Overdue(effects) = waiting.begin_at(&a, now) else {
                panic!("a previously selected draft cannot start at its deadline");
            };
            deadline_returns(&effects, &[("A", &a)]);
            assert_eq!(waiting.standing("A"), None);
            assert!(waiting.overdue(deadline).is_empty());
            assert!(matches!(waiting.next(retry), Next::Idle));
        }
    }
}

#[test]
fn web_custody_checks_other_lanes_for_overdue_drafts_after_selection() {
    let retry = Instant::now();
    let mut waiting = Waiting::with_item_expiry();
    let old = queue(&mut waiting, send("A", SEAT), retry);
    next_is(&mut waiting, retry, &old);
    waiting.hold(&old, WaitClass::Busy, retry);
    let live = queue(
        &mut waiting,
        send("B", "peer"),
        retry + Duration::from_mins(10),
    );
    let deadline = retry + Duration::from_mins(30);
    assert!(
        waiting
            .overdue(deadline - Duration::from_millis(1))
            .is_empty()
    );
    next_is(&mut waiting, retry, &live);

    let Begin::Overdue(effects) = waiting.begin_at(&live, deadline) else {
        panic!("expiry in another lane precedes the selected carry");
    };
    deadline_returns(&effects, &[("A", &old)]);
    assert_eq!(waiting.standing("B"), Some(Standing::Queued));
    next_is(&mut waiting, retry, &live);
    assert!(matches!(waiting.begin_at(&live, deadline), Begin::Started));
}

#[test]
fn expiry_returns_a_pre_input_rearm_and_keeps_a_rearmed_unknown_head_paused() {
    let now = Instant::now();
    let mut waiting = Waiting::with_item_expiry();
    let doubt = queue(&mut waiting, send("A", SEAT), now);
    next_is(&mut waiting, now, &doubt);
    assert!(matches!(waiting.begin_at(&doubt, now), Begin::Started));
    waiting.settle(&doubt, Settled::Unknown("no input receipt".into()), now);
    waiting.retry("A").unwrap();
    waiting.confirm("A", true).unwrap();
    next_is(&mut waiting, now, &doubt);
    assert!(matches!(waiting.begin_at(&doubt, now), Begin::Started));
    // The confirmed attempt took no input. This cannot prove what happened
    // on the first attempt.
    waiting.settle(&doubt, Settled::Rearm(WaitClass::Attention), now);

    let clean = queue(&mut waiting, send("C", "peer"), now);
    next_is(&mut waiting, now, &clean);
    assert!(matches!(waiting.begin_at(&clean, now), Begin::Started));
    waiting.settle(&clean, Settled::Rearm(WaitClass::Attention), now);
    let tail = queue(&mut waiting, send("B", SEAT), now + Duration::from_mins(10));

    let deadline = now + Duration::from_mins(30);
    let effects = waiting.overdue(deadline);
    deadline_returns(&effects, &[("C", &clean)]);
    assert_eq!(waiting.standing("A"), Some(Standing::Paused("unknown")));
    assert_eq!(waiting.standing("B"), Some(Standing::Queued));
    assert!(matches!(waiting.next(deadline), Next::Idle));

    let deadline = now + Duration::from_mins(40);
    let effects = waiting.overdue(deadline);
    deadline_returns(&effects, &[("B", &tail)]);
    assert_eq!(waiting.standing("A"), Some(Standing::Paused("unknown")));
    assert!(matches!(waiting.next(deadline), Next::Idle));

    waiting.retry("A").unwrap();
    waiting.confirm("A", true).unwrap();
    assert!(waiting.overdue(deadline).is_empty());
    next_is(&mut waiting, deadline, &doubt);
    assert!(matches!(waiting.begin_at(&doubt, deadline), Begin::Started));
}

#[test]
fn a_legacy_queue_still_returns_its_lane_when_the_head_expires() {
    let now = Instant::now();
    let mut waiting = Waiting::new();
    let a = queue(&mut waiting, send("A", SEAT), now);
    let b = queue(&mut waiting, send("B", SEAT), now + Duration::from_mins(10));
    let deadline = now + Duration::from_mins(30);
    assert!(waiting.overdue(deadline).is_empty());
    let Next::Expired(effects) = waiting.next(deadline) else {
        panic!("the legacy queue expires its lane");
    };
    assert_eq!(
        effects,
        [
            Effect::Return {
                id: "A".into(),
                text: "words of A".into(),
                why: format!("failed: expired after 30 min — {SEAT} stayed ready"),
                keep: Some(a),
                claim: None,
            },
            Effect::Return {
                id: "B".into(),
                text: "words of B".into(),
                why: format!("not sent: an earlier message to {SEAT} failed"),
                keep: Some(b),
                claim: None,
            },
        ]
    );
    assert!(matches!(waiting.next(deadline), Next::Idle));
}

#[test]
fn web_attempt_exhaustion_still_returns_the_lane_when_its_drafts_are_also_overdue() {
    let now = Instant::now();
    let mut waiting = Waiting::with_item_expiry();
    let a = queue(&mut waiting, send("A", SEAT), now);
    let b = queue(&mut waiting, send("B", SEAT), now);
    for attempt in 0..20 {
        let retry = now + Duration::from_secs(attempt * 10);
        assert!(waiting.overdue(retry).is_empty());
        next_is(&mut waiting, retry, &a);
        assert!(matches!(waiting.begin_at(&a, retry), Begin::Started));
        waiting.settle(&a, Settled::Rearm(WaitClass::Attention), retry);
    }

    let deadline = now + Duration::from_mins(30);
    assert!(waiting.overdue(deadline).is_empty());
    let Next::Expired(effects) = waiting.next(deadline) else {
        panic!("attempt exhaustion must still fail the lane");
    };
    assert_eq!(
        effects,
        [
            Effect::Return {
                id: "A".into(),
                text: "words of A".into(),
                why: format!("failed: {SEAT} changed state under delivery 20 times"),
                keep: Some(a),
                claim: None,
            },
            Effect::Return {
                id: "B".into(),
                text: "words of B".into(),
                why: format!("not sent: an earlier message to {SEAT} failed"),
                keep: Some(b),
                claim: None,
            },
        ]
    );
    assert!(matches!(waiting.next(deadline), Next::Idle));
}

#[test]
fn overdue_web_followers_leave_both_kinds_of_paused_head_in_place() {
    let now = Instant::now();
    for (settled, label) in [
        (Settled::Unknown("no input receipt".into()), "unknown"),
        (Settled::Uncertain, "uncertain"),
    ] {
        let mut waiting = Waiting::with_item_expiry();
        let a = queue(&mut waiting, send("A", SEAT), now);
        next_is(&mut waiting, now, &a);
        assert!(matches!(waiting.begin_at(&a, now), Begin::Started));
        waiting.settle(&a, settled, now);
        let b = queue(&mut waiting, send("B", SEAT), now + Duration::from_mins(10));
        let c = queue(&mut waiting, send("C", SEAT), now + Duration::from_mins(20));

        let deadline = now + Duration::from_mins(40);
        assert!(
            waiting
                .overdue(deadline - Duration::from_millis(1))
                .is_empty()
        );
        let effects = waiting.overdue(deadline);
        deadline_returns(&effects, &[("B", &b)]);
        assert_eq!(waiting.standing("A"), Some(Standing::Paused(label)));
        assert_eq!(waiting.standing("C"), Some(Standing::Queued));
        assert!(matches!(waiting.next(deadline), Next::Idle));

        assert!(matches!(waiting.close(Some("A")), Close::Withdrawn(_)));
        next_is(&mut waiting, deadline, &c);
    }
}
