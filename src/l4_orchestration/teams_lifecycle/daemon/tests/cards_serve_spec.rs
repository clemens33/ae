//! The instance cards in the running Teams bridge: the real loop starts the writer.

#![allow(clippy::disallowed_methods, reason = "the test owns its scratch root")]

use std::time::{Duration, Instant};

use super::super::super::tests::{SEND_TOOL, plant_settings_files};
use super::super::Timers;
use super::reach_step::Gateway;
use crate::cards::{Bridge, Told, fake_gh::Rig};
use crate::teams::{Client, Live, Pumps, Worker, load_settings};
use crate::telegram::bridge::Machine;

/// Run the loop of the daemon on `rig` until `done` or for 20 seconds. `endpoint` is its gateway.
fn serve(rig: &Rig, endpoint: &str, done: impl Fn() -> bool) {
    assert!(
        !crate::doors::no_autostart(),
        "AE_NO_AUTOSTART switches the writer off"
    );
    let (cards, config) = (rig.noted("ae/config"), rig.paths().config);
    let paths = plant_settings_files(&rig.base, endpoint, true);
    let (_, cards) = cards.split_once("[features]").expect("the cards");
    let teams = rig.noted("ae/config") + "\n[features]" + cards;
    std::fs::write(&config, &teams).expect("the config");
    let running = std::thread::spawn(move || {
        let state = paths.ae_home.join("teams");
        std::fs::create_dir_all(&state).expect("the bridge state");
        let settings = load_settings(&paths.config, &paths.home);
        let settings = settings.expect("settings").expect("a section");
        let now = crate::time::Timestamp::now().epoch();
        let mut worker = Worker::open(Client::new(settings.clone()), &state, now).expect("worker");
        let mut pumps = Pumps::new(&state, &settings, now - 600).expect("pumps");
        let timers = Timers::new(now, Duration::from_mins(10));
        let world = Machine::under(paths.roots());
        let effects = Live::new(
            paths.ae_home.clone(),
            paths.home.clone(),
            paths.config.clone(),
        );
        let parts = (&mut worker, &mut pumps);
        super::super::serve(timers, parts, (&world, &effects, &paths), &mut Vec::new())
    });
    let until = Instant::now() + Duration::from_secs(20);
    while !done() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(1));
    let off = teams.replace("enabled = true", "enabled = false");
    std::fs::write(config.with_extension("stop"), off).expect("the stop");
    std::fs::rename(config.with_extension("stop"), &config).expect("the stop");
    assert_eq!(running.join().expect("the loop ends"), 0);
}

#[test]
fn cards_list_the_running_loop_starts_the_writer() {
    let rig = Rig::live();
    rig.recorder();
    serve(&rig, "http://127.0.0.1:9/mcp", || {
        !rig.noted("sent").is_empty()
    });
    let (sent, calls) = (rig.noted("sent"), rig.noted("calls"));
    assert!(sent.contains("name: alpha"), "{calls}");
}

/// Teams is the only bridge here, so the line goes out as one post through the gateway. Kills a
/// bare line, which the bridge would read back as words of the owner.
#[test]
fn cards_alert_the_running_loop_posts_the_owed_line_once() {
    let (rig, gateway) = (Rig::live(), Gateway::new());
    rig.edit("enabled = true", "enabled = false");
    rig.edit("[features]", "[teams]\nenabled = true\n\n[features]");
    for minute in (0..=30).step_by(5) {
        rig.pass(Bridge::Teams, minute, &mut |_| Told::Refused);
    }
    let posts = || gateway.seen().concat().matches(SEND_TOOL).count();
    serve(&rig, &gateway.endpoint, || posts() > 0);
    assert_eq!(posts(), 1);
    let seen = gateway.seen().concat();
    let (_, post) = seen.split_once(SEND_TOOL).expect("a post");
    let marked = post.starts_with("[ae ") && post.contains("no new card from");
    assert!(marked, "{post}");
}
