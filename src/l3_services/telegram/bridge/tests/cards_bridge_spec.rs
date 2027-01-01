//! The instance cards in the running Telegram bridge: the real pump starts the writer, and `/board`
//! of the owner shows the cards without any local board.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::{Relay, pump, spawn_inbound};
use super::Knobs;
use crate::cards::{Bridge, Told, fake_gh::Rig};
use crate::telegram::inbound::Policy;
use crate::telegram::scope::Scope;
use crate::telegram::tests::{CHAT, Fake, Reply};

/// Run both threads of the bridge on `rig` with these messages, each a sender and a text, until
/// `done` or for 20 seconds. The texts that the chat got.
fn bridge(rig: &Rig, sent: &[(i64, &str)], once: bool, done: &dyn Fn(&str) -> bool) -> String {
    assert!(
        !crate::doors::no_autostart(),
        "AE_NO_AUTOSTART switches the writer off"
    );
    let paths = rig.paths();
    let _ = std::fs::remove_dir_all(paths.state());
    std::fs::create_dir_all(paths.state()).expect("the bridge state");
    let date = crate::time::Timestamp::now().epoch();
    let batch = (1..).zip(sent).map(|(id, (from, text))| {
        format!(
            r#"{{"update_id":{id},"message":{{"text":"{text}","date":{date},"from":{{"id":{from}}},"chat":{{"id":{CHAT},"type":"private"}}}}}}"#
        )
    });
    let batch = batch.collect::<Vec<_>>().join(",");
    let fake = Fake::start(vec![Reply::Phone(Arc::new(Mutex::new(VecDeque::from([
        batch,
    ]))))]);
    let posts = || {
        let requests = fake.requests().into_iter();
        let posts = requests.filter(|seen| seen.path.ends_with("/sendMessage"));
        posts.map(|seen| seen.body + "\n").collect::<String>()
    };
    let (api, stop) = (Arc::new(fake.api()), Arc::new(AtomicBool::new(false)));
    let census = crate::settings_menu::role_holder;
    let relay = Relay::new(i64::MIN, paths.config.clone(), Scope::default(), census);
    let knobs = Knobs {
        outbound_interval: Duration::from_millis(50),
        once,
        ..Knobs::default()
    };
    let (words, inbox) = std::sync::mpsc::channel();
    let policy = Policy::new(CHAT, vec!["42".to_owned()]);
    let halt = Arc::clone(&stop);
    let poller = spawn_inbound(Arc::clone(&api), policy, &paths, knobs, &relay, words, halt);
    let (to, place, by, halt) = (&*api, &paths, &relay, &*stop);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let ended = pump(to, place, knobs, by, Some(&inbox), halt, &mut Vec::new());
            assert_eq!(ended.expect("the pump runs"), 0);
        });
        let until = Instant::now() + Duration::from_secs(if once { 2 } else { 20 });
        while !done(&posts()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        // A second copy would follow at once.
        std::thread::sleep(Duration::from_millis(500));
        stop.store(true, Ordering::Relaxed);
    });
    poller.join().expect("the poller ends");
    posts()
}

#[test]
fn cards_list_the_running_pump_starts_the_writer_and_one_single_pass_does_not() {
    let rig = Rig::live();
    rig.recorder();
    bridge(&rig, &[], true, &|_| false);
    assert_eq!(rig.noted("calls"), "", "a single pass asks nobody");
    bridge(&rig, &[], false, &|_| !rig.noted("sent").is_empty());
    let (sent, calls) = (rig.noted("sent"), rig.noted("calls"));
    assert!(sent.contains("name: alpha"), "{calls}");
}

/// Kills cards behind a running orchestrator, cards for a stranger, and a changed old answer.
#[test]
fn cards_list_board_shows_the_cards_to_the_owner_without_a_local_board() {
    let rig = Rig::live();
    rig.run(30, 30);
    let asked = [(43, "/board"), (42, "/board")];
    let shown = bridge(&rig, &asked, false, &|got| got.contains("beta"));
    let gone = "Board unavailable: no proven orchestrator.";
    let parts: Vec<&str> = shown.split("no card from beta yet").collect();
    assert!(parts.len() == 2 && parts[0].contains(gone), "{shown}");
    rig.edit("cards = on", "cards = off");
    let old = bridge(&rig, &[(42, "/board")], false, &|got| !got.is_empty());
    let same = old.contains(gone);
    assert!(same, "{old}");
    assert!(!old.contains("beta") && old.lines().count() == 1, "{old}");
}

#[test]
fn cards_alert_the_running_pump_brings_the_line_that_the_other_bridge_found() {
    let rig = Rig::live();
    for minute in (0..=30).step_by(5) {
        rig.pass(Bridge::Teams, minute, &mut |_| Told::Sent);
    }
    let got = bridge(&rig, &[], false, &|got| got.contains("no new card"));
    let count = got.matches("no new card from gamma since").count();
    assert_eq!(count, 1, "{got}");
}
