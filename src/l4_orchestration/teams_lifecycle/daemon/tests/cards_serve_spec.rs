//! The instance cards in the running Teams bridge: the real loop starts the writer.

#![allow(clippy::disallowed_methods, reason = "the test owns its scratch root")]

use std::time::{Duration, Instant};

use super::super::super::tests::{FAKE_CHANNEL, FAKE_TEAM, SEND_TOOL, plant_settings_files};
use super::super::Timers;
use super::reach_step::Gateway;
use crate::cards::fake_gh::{ALPHA, BETA, GAMMA, REPO, Rig};
use crate::cards::{Bridge, Told};
use crate::json::{self, Value};
use crate::teams::{Client, Live, Pumps, Worker, load_settings};
use crate::telegram::bridge::Machine;
use crate::time::Timestamp;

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

/// The first value of `key` in the saved state. Its head stands before every card.
fn saved(rig: &Rig, key: &str) -> String {
    let state = rig.noted("ae/cards/state");
    let value = state.lines().find_map(|line| line.strip_prefix(key));
    value.expect("a saved value").to_owned()
}

/// Move the last turn back by five minutes, so the next start of the loop does a whole turn.
fn make_due(rig: &Rig) {
    let last = saved(rig, "last: ");
    let earlier = last.parse::<i64>().expect("a time") - 300;
    let state = rig.noted("ae/cards/state");
    let state = state.replace(&format!("last: {last}"), &format!("last: {earlier}"));
    std::fs::write(rig.base.join("ae/cards/state"), state).expect("the state");
}

/// Kills a lost or doubled line, a wrong destination, and a quiet turn that speaks. An attempt is
/// what the gateway saw, a post is what it answered.
#[test]
fn cards_post_one_silence_and_one_return_reach_the_configured_channel() {
    let (rig, gateway) = (Rig::live(), Gateway::new());
    rig.edit("enabled = true", "enabled = false");
    rig.edit("[features]", "[teams]\nenabled = true\n\n[features]");
    for minute in (0..=30).step_by(5) {
        rig.pass(Bridge::Teams, minute, &mut |_| Told::Refused);
    }
    // The loop asks the program. It knows the same issues, one file each.
    let issues = format!("https://api.github.com/repos/{REPO}/issues");
    rig.program(&format!(
        r#"d="${{0%/*}}"
case "$5 $6" in
PATCH*)
  body=$(/bin/cat "$8")
  printf '{{"number":12,"url":"{issues}/12",%s' "${{body#?}}" > "$d/part"
  /bin/mv "$d/part" "$d/issue-12" && /bin/cat "$d/issue-12" ;;
*/issues/*) /bin/cat "$d/issue-${{6##*/}}" ;;
*) printf '{{"full_name":"{REPO}","private":true}}' ;;
esac"#
    ));
    let shelve = |number: i64, body: Value| {
        let url = Value::str(format!("{issues}/{number}"));
        let issue = Value::obj([("number", Value::Num(number)), ("url", url), ("body", body)]);
        std::fs::write(rig.base.join(format!("issue-{number}")), issue.render()).expect("an issue");
    };
    shelve(ALPHA, Value::str(rig.gh.own()));
    shelve(BETA, Value::Null);
    serve(&rig, &gateway.endpoint, || !gateway.posts().is_empty());
    // The card of the neighbour keeps its awake hours. It is one revision later and written now.
    let written = Timestamp::from_epoch(rig.zero).to_string();
    let card = rig.gh.world().bodies[&GAMMA].replace("rev: 5\n", "rev: 6\n");
    let card = card.replace(&written, &Timestamp::now().to_string());
    shelve(GAMMA, Value::str(card));
    make_due(&rig);
    serve(&rig, &gateway.endpoint, || gateway.posts().len() > 1);
    assert_eq!(gateway.posts().len(), 2, "one silence and one return");

    // A whole quiet turn saves and publishes a new own revision.
    make_due(&rig);
    let before = saved(&rig, "rev: ");
    let published = || {
        let rev = saved(&rig, "rev: ");
        rev != before && rig.noted("issue-12").contains(&format!("rev: {rev}"))
    };
    serve(&rig, &gateway.endpoint, published);
    assert!(published() && saved(&rig, "note: ").is_empty(), "no turn");

    let posts = gateway.posts();
    let attempts = gateway.seen().concat().matches(SEND_TOOL).count();
    assert_eq!((attempts, posts.len()), (2, 2), "{posts:?}");
    let silence = format!("no new card from gamma since {}Z", &written[11..16]);
    for (post, line) in posts.iter().zip([&*silence, "new card from gamma again"]) {
        let args = json::parse(post).expect("the arguments");
        let got = ["team_id", "channel_id", "content"].map(|key| args.get_str(key));
        let content = &*format!("[ae cards] {line}");
        assert_eq!(got, [FAKE_TEAM, FAKE_CHANNEL, content].map(Some));
    }
}
