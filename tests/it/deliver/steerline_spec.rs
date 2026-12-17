//! The owner reads the current reason on the real app frame and the live web
//! response. The private pane supplies Codex's busy frame and a real process
//! proof. Journal markers witness a new read even when the notice is absent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ae::web::clock::SystemClock;
use ae::web::server::{self, NoProbe, Options};
use ae::web::state::LiveSource;

use super::{
    CURRENT_MISSING, NOTICE_PREFIX, OffRecord, REFUSED_VERSION, UNKNOWN, WAIT_WORDS, Web, Writer,
    append_control, await_evidence, chat_seat, read_chat_meta, replace_chat_meta, start_row,
    write_refusal,
};

const READ_WAIT: Duration = Duration::from_secs(20);
const BEFORE_SETTLE: Duration = Duration::from_secs(9);
const FIRST_READ: &str = "Owner observed this Codex start";
const SAME_REASON: &str = "Owner came back to the same reason";
const OTHER_REASON: &str = "Owner observed another reason";
const ADMITTED: &str = "Owner observed the proved start";

fn app(writer: &Writer) -> String {
    let pane = writer.console(false);
    writer.tmux(&["resize-window", "-t", &pane, "-x", "300", "-y", "45"]);
    writer.raw(&pane, "i");
    writer.wait(&pane, "SETUP: app composer", crate::app_mode::writing);
    pane
}

fn web(writer: &Writer) -> Web {
    let listener = server::start(Options {
        port: 0,
        clock: Arc::new(SystemClock),
        source: Arc::new(LiveSource::new(
            writer.root.clone(),
            writer.root.join("config"),
        )),
        probe: Arc::new(NoProbe),
        links: Arc::new(|_| {}),
        version: "web-steerline-test".to_owned(),
    })
    .expect("SETUP: listen on a private loopback port");
    let mut web = Web::login(listener.addr(), &listener.link());
    web.listen = Some(listener);
    web
}

fn web_state(web: &Web, writer: &Writer) -> String {
    let reply = web.get("/api/state");
    assert_eq!(reply.status, 200);
    let route = reply.value.get("route").expect("SETUP: live send route");
    assert_eq!(route.get_str("to"), Some(writer.home.as_str()));
    assert_eq!(route.get_str("seat"), Some("lead"));
    reply.value.render()
}

fn frame(read: &impl Fn() -> String, marker: &str, reason: Option<&str>) {
    let expected = reason.map(|why| format!("{NOTICE_PREFIX}{why}; {WAIT_WORDS}"));
    let mut last = String::new();
    let seen = await_evidence(READ_WAIT, || {
        last = read();
        if !last.contains(marker) {
            return None;
        }
        match &expected {
            Some(line) if last.contains(line) => {
                assert_eq!(last.matches(NOTICE_PREFIX).count(), 1, "{last}");
                Some(())
            }
            None if !last.contains(NOTICE_PREFIX) => Some(()),
            _ => None,
        }
    });
    assert!(
        seen.is_some(),
        "for {marker:?}, expected {expected:?}; last rendered view:\n{last}"
    );
}

fn recorded(writer: &Writer, read: impl Fn() -> String) {
    let ready = read_chat_meta(writer);
    write_refusal(writer, &ready, OffRecord::Current, "0.179.0");
    append_control(writer, 0, FIRST_READ);
    frame(&read, FIRST_READ, Some(REFUSED_VERSION));

    append_control(writer, 1, SAME_REASON);
    frame(&read, SAME_REASON, Some(REFUSED_VERSION));

    write_refusal(writer, &ready, OffRecord::Current, "unknown timeout");
    append_control(writer, 2, OTHER_REASON);
    frame(&read, OTHER_REASON, Some(UNKNOWN));

    replace_chat_meta(writer, &ready);
    append_control(writer, 3, ADMITTED);
    frame(&read, ADMITTED, None);
}

fn unrecorded(writer: &Writer, read: impl Fn() -> String) {
    let ready = read_chat_meta(writer);
    let missing = ready.replace(&format!("{}\n", start_row(&ready)), "");
    let published = Instant::now();
    replace_chat_meta(writer, &missing);
    append_control(writer, 0, FIRST_READ);

    let observed = await_evidence(BEFORE_SETTLE, || {
        let seen = read();
        seen.contains(FIRST_READ).then_some(seen)
    })
    .expect("SETUP: witness a read during the settle interval");
    assert!(
        published.elapsed() < BEFORE_SETTLE,
        "SETUP: the first witnessed read must precede the settle deadline"
    );
    assert!(!observed.contains(NOTICE_PREFIX), "{observed}");
    while published.elapsed() < BEFORE_SETTLE {
        let seen = read();
        if published.elapsed() < BEFORE_SETTLE {
            assert!(!seen.contains(NOTICE_PREFIX), "shown too early: {seen}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    frame(&read, FIRST_READ, Some(CURRENT_MISSING));

    append_control(writer, 1, SAME_REASON);
    frame(&read, SAME_REASON, Some(CURRENT_MISSING));

    replace_chat_meta(writer, &ready);
    append_control(writer, 2, ADMITTED);
    frame(&read, ADMITTED, None);
}

#[test]
fn app_steerline_replaces_the_reason_once_and_clears_when_admitted() {
    let writer = chat_seat("sl-app-known", true);
    let pane = app(&writer);
    recorded(&writer, || writer.screen(&pane));
}

#[test]
fn app_steerline_waits_for_an_unrecorded_start_to_settle() {
    let writer = chat_seat("sl-app-missing", true);
    let pane = app(&writer);
    unrecorded(&writer, || writer.screen(&pane));
}

#[test]
fn web_steerline_replaces_the_reason_once_and_clears_when_admitted() {
    let writer = chat_seat("sl-web-known", true);
    let web = web(&writer);
    recorded(&writer, || web_state(&web, &writer));
}

#[test]
fn web_steerline_waits_for_an_unrecorded_start_to_settle() {
    let writer = chat_seat("sl-web-missing", true);
    let web = web(&writer);
    unrecorded(&writer, || web_state(&web, &writer));
}
