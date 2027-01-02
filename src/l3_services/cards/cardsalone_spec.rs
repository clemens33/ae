//! The watchdog is a reader and writer, never an alert destination.
//! Drive minute boundaries through the same file that the two bridges share.

use super::fake_gh::{GAMMA, NOW, Rig, peer};
use super::observer::publish;
use super::{Bridge, Pump, Told, parse};
use std::time::{Duration, Instant};

fn alone(rig: &Rig, first: i64, last: i64) {
    for minute in (first..=last).step_by(5) {
        publish(&rig.paths(), rig.at(minute));
    }
}

fn watched() -> Rig {
    let rig = Rig::new();
    rig.gh.put(GAMMA, peer(GAMMA, 5, NOW));
    rig
}

fn phase(rig: &Rig, expected: &str) {
    let text = rig.noted("ae/cards/state");
    let row = text.lines().find(|line| line.starts_with("watch: gamma "));
    assert_eq!(
        row.and_then(|s| s.split(' ').next_back()),
        Some(expected),
        "{text}"
    );
}

#[test]
fn cards_alone_all_writers_share_the_lock_and_the_five_minutes() {
    let rig = watched();
    rig.edit("enabled = true", "enabled = false");
    alone(&rig, 0, 0);
    assert_eq!(
        rig.gh.take("PATCH").len(),
        1,
        "the first writer has no bridge"
    );
    let first = parse(rig.gh.own().as_bytes()).expect("the published body");
    assert_eq!((first.name.as_str(), first.at), ("alpha", NOW));
    let lock = rig.paths().ae_home.join("cards/lock");
    let held = crate::store::lock(&lock, Duration::ZERO).expect("free after the turn");
    alone(&rig, 5, 5);
    assert!(rig.gh.take("").is_empty());
    drop(held);
    rig.pass(Bridge::Teams, 5, &mut |_| panic!("early line"));
    assert_eq!(
        rig.gh.take("PATCH").len(),
        1,
        "the missed lock took no turn"
    );
    publish(&rig.paths(), rig.at(10) - 1);
    assert!(rig.gh.take("").is_empty(), "299 seconds is too soon");
    alone(&rig, 10, 10);
    assert_eq!(rig.gh.take("PATCH").len(), 1);
    for _ in 0..5 {
        alone(&rig, 10, 10);
    }
    assert!(rig.run(10, 14).is_empty() && rig.gh.take("").is_empty());
    let last = parse(rig.gh.own().as_bytes()).expect("the last body");
    assert_eq!((last.rev, last.at), (first.rev + 2, rig.at(10)));
}

#[test]
fn cards_alone_only_the_owner_bridge_can_settle_silence_and_return() {
    for (owner, other) in [
        (Bridge::Telegram, Bridge::Teams),
        (Bridge::Teams, Bridge::Telegram),
    ] {
        let rig = watched();
        if owner == Bridge::Teams {
            rig.edit("enabled = true", "enabled = false");
            rig.edit("[features]", "[teams]\nenabled = true\n\n[features]");
        }
        alone(&rig, 0, 35);
        assert_eq!(rig.gh.take("PATCH").len(), 8);
        phase(&rig, "due");
        let mut lines = Vec::new();
        for (minute, owed, settled) in [(35, "due", "sent"), (45, "back", "")] {
            rig.pass(other, minute, &mut |line| panic!("wrong route: {line}"));
            rig.pass(owner, minute, &mut |_| Told::Refused);
            phase(&rig, owed);
            rig.pass(owner, minute, &mut |s| {
                lines.push(s.to_owned());
                Told::Sent
            });
            phase(&rig, settled);
            assert!(rig.gh.take("").is_empty(), "inside the saved turn");
            if minute == 35 {
                rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(40)));
                alone(&rig, 40, 45);
                assert_eq!(rig.gh.take("PATCH").len(), 2);
                phase(&rig, "back");
            }
        }
        assert_eq!(
            lines,
            [
                "no new card from gamma since 12:00Z",
                "new card from gamma again"
            ]
        );
        alone(&rig, 50, 50);
        assert_eq!(rig.run(50, 55), []);
    }
}

#[test]
fn cards_alone_a_return_before_delivery_cancels_the_debt_and_an_outage_pauses_it() {
    let rig = watched();
    alone(&rig, 0, 30);
    phase(&rig, "due");
    rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(35)));
    alone(&rig, 35, 35);
    phase(&rig, "");
    assert_eq!(rig.run(35, 60), []);
    alone(&rig, 65, 65);
    phase(&rig, "due");
    rig.gh.fail(None, "");
    alone(&rig, 70, 70);
    assert_eq!(rig.run(71, 71), [], "no offer after a failed turn");
    rig.gh.heal();
    alone(&rig, 75, 100);
    assert_eq!(rig.run(100, 100), [], "only 25 minutes of good reads");
    alone(&rig, 105, 105);
    assert_eq!(
        rig.run(105, 105),
        [(105, "no new card from gamma since 12:35Z".to_owned())]
    );
}

/// A turn found the neighbour quiet, then finished while the relay was trying the lock.
/// Losing the election must not cost the line or keep yesterday's right to speak.
#[test]
fn cards_alone_a_lock_miss_renews_the_teams_route_inside_the_same_turn() {
    use std::sync::mpsc;
    assert!(!crate::doors::no_autostart());
    let rig = Rig::live();
    rig.edit("enabled = true", "enabled = false");
    rig.edit("[features]", "[teams]\nenabled = true\n\n[features]");
    alone(&rig, 0, 30);
    phase(&rig, "due");
    let paths = rig.paths();
    let held = crate::store::lock(&paths.ae_home.join("cards/lock"), Duration::ZERO).expect("free");
    rig.recorder();
    let (tx, rx) = mpsc::channel();
    let mut pump = Pump::default();
    let tick = |pump: &mut Pump, stale| {
        pump.tick(&paths, Bridge::Teams, || {
            let tx = tx.clone();
            move |line: &str| {
                tx.send((stale, line.to_owned())).expect("the owner route");
                if stale { Told::Sent } else { Told::Refused }
            }
        });
    };
    tick(&mut pump, true);
    let deadline = Instant::now() + Duration::from_secs(12);
    while pump.task.as_ref().is_some_and(|job| !job.is_finished()) {
        assert!(
            Instant::now() < deadline,
            "the first tick waited for the lock"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(pump.task.is_some() && rx.try_recv().is_err());
    drop(held);
    let offered = loop {
        tick(&mut pump, false);
        if let Ok(offer) = rx.recv_timeout(Duration::from_millis(50)) {
            break offer;
        }
        assert!(
            Instant::now() < deadline,
            "the next ticks lost a whole turn"
        );
    };
    assert!(
        !offered.0 && offered.1.contains("no new card from gamma"),
        "{offered:?}"
    );
    pump.task
        .take()
        .expect("a new turn")
        .join()
        .expect("the offer finished");
    phase(&rig, "due");
    assert!(rig.noted("calls").is_empty(), "a second exchange");
    let mut told = Vec::new();
    rig.pass(Bridge::Teams, 31, &mut |line| {
        told.push(line.to_owned());
        Told::Sent
    });
    assert_eq!(told, [offered.1]);
    phase(&rig, "sent");
}

#[test]
fn cards_alone_a_bridge_waits_for_a_read_before_declaring_silence() {
    let rig = watched();
    alone(&rig, 0, 20);
    publish(&rig.paths(), rig.at(26));
    rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(29)));
    assert_eq!(rig.run(30, 30), [], "no alarm from the old read");
    assert_eq!(rig.run(31, 31), [], "no return without an alarm");
}

#[test]
fn cards_alone_an_interrupted_exchange_defers_the_owed_line() {
    let rig = watched();
    alone(&rig, 0, 30);
    phase(&rig, "due");
    // The writer reserved the next turn but died before saving the result.
    let saved = rig.noted("ae/cards/state");
    let interrupted = saved
        .replace(
            &format!("last: {}", rig.at(30)),
            &format!("last: {}", rig.at(35)),
        )
        .replace(
            &format!("watch: gamma {} due", rig.zero),
            "watch: gamma 0 due",
        );
    std::fs::write(rig.base.join("ae/cards/state"), interrupted).expect("interrupted turn");
    assert_eq!(rig.run(36, 36), [], "wait for a good read");
    assert_eq!(
        rig.run(40, 70),
        [(70, "no new card from gamma since 12:00Z".to_owned())]
    );
}

#[test]
fn cards_alone_two_ticks_start_one_bridge_turn() {
    assert!(!crate::doors::no_autostart());
    let rig = Rig::live();
    publish(&rig.paths(), rig.at(30));
    let mut pump = Pump::default();
    let mut starts = 0;
    for _ in 0..2 {
        pump.tick(&rig.paths(), Bridge::Telegram, || {
            starts += 1;
            |_: &str| Told::Sent
        });
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    while pump.task.as_ref().is_some_and(|job| !job.is_finished()) {
        assert!(
            Instant::now() < deadline,
            "bridge still running after {starts} starts"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(starts, 1);
}

#[test]
fn cards_alone_the_switch_stops_the_bridge() {
    if crate::doors::no_autostart() {
        let rig = Rig::live();
        Pump::default().tick(&rig.paths(), Bridge::Telegram, || -> fn(&str) -> Told {
            panic!("a disabled bridge started a turn")
        });
        return;
    }
    let exe = crate::shape::resolved_exe().expect("test binary");
    let child = crate::transport::run_background(
        std::path::Path::new("/usr/bin/env"),
        &[
            "AE_NO_AUTOSTART=1",
            exe.to_str().expect("test path"),
            "cards_alone_the_switch_stops_the_bridge",
        ],
    )
    .expect("run with the switch");
    let report = String::from_utf8_lossy(&child.stderr);
    assert!(
        child.status.success() && report.contains("1 passed"),
        "{}: {report}",
        child.status
    );
}
