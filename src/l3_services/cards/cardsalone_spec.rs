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
