//! A real restart with one open ask. The request belongs to lead, not its sender bob.
use super::{CONFIG, Rig, WAIT, app_frame, command, lands};
use crate::o6ctx_spec::bcrash_context_spec::between;
use ae::time::Timestamp;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const LEAD: [&str; 2] = ["lead", "main"];
const BOB: [&str; 2] = ["bob", "worker.0"];
const ASK: &str = "one  attn:ask  rank:0  lead\n";

fn request(r: &Rig, action: &str, number: u32, at: i64) {
    let dir = r.dir("one");
    let meta = ae::meta::Meta::read(&dir).expect("session meta");
    let session = ["one", meta.session_id().expect("session id")];
    let (from, to) = if action == "ask" {
        (BOB, LEAD)
    } else {
        (LEAD, BOB)
    };
    let original = between(session, action, number, from, to);
    let (_, fields) = original.split_once(',').expect("after timestamp");
    let row = format!(r#"{{"ts":"{}",{fields}"#, Timestamp::from_epoch(at));
    ae::store::open(&dir).append_event(&row).expect("journal");
}

fn crashed(tag: &str) -> Rig {
    let r = Rig::split(tag);
    let config = CONFIG
        .replace("lead = idle", "lead = idle\nbob = idle")
        .replace("main = lead", "main = lead\nworkers = bob");
    std::fs::write(
        r.home.join("config"),
        format!("{config}watchdog = false\nchat = off\n"),
    )
    .expect("two harmless seats");
    r.launch("one");
    let dir = r.dir("one");
    let read = |file: &str| std::fs::read_to_string(dir.join(file));
    crate::support::seat_recorded(read, Instant::now() + WAIT);
    request(&r, "ask", 1, Timestamp::now().epoch() - 60);
    r.stop("one");
    ae::watchdog_glue::touch_beat(&dir).expect("a recent crash");
    r
}

fn app(r: &Rig) -> (String, PathBuf) {
    let rc = r.scratch.join("rc");
    let pane = r.pane("host", &command(&[], &rc, true));
    r.wait(&pane, "plain ae after the crash", |s| lands(s, "one"));
    assert!(r.has_session("one"));
    (pane, rc)
}

#[test]
fn restore_explains_the_skip_and_the_debt_in_the_app_and_on_the_terminal() {
    let r = crashed("kreport");
    r.launch("held");
    assert_eq!(r.run(&["stop", "held"], "stop").code, Some(0));
    let (pane, rc) = app(&r);
    let report = |s: &str| {
        s.contains("skipped held: stopped through ae")
            && s.contains("one has open requests: lead 1")
    };
    r.wait(&pane, "both notices inside the app", |s| {
        lands(s, "one") && report(s)
    });
    std::thread::sleep(Duration::from_secs(8));
    let frame = r.screen(&pane);
    assert!(lands(&frame, "one") && report(&frame), "{frame}");
    assert_eq!(r.quit(&pane, &rc), "0");
    r.wait(&pane, "both notices after leaving the app", |s| {
        !app_frame(s) && report(s)
    });
    assert!(!r.has_session("held"));
}

fn observe(r: &Rig, word: &str) {
    let (ok, panes) = r.tmux(&[
        "list-panes",
        "-s",
        "-t",
        "one",
        "-F",
        "#{@ae_slot} #{pane_id}",
    ]);
    assert!(ok, "{panes}");
    let pane = |slot: &str| {
        panes
            .lines()
            .find_map(|line| line.strip_prefix(slot))
            .unwrap_or_else(|| panic!("no {slot} in {panes}"))
    };
    let lead = pane("main ");
    let bob = pane("worker.0 ");
    assert!(
        r.tmux(&["set-option", "-p", "-t", lead, "@ae_observed", word])
            .0
    );
    let now = Timestamp::now().epoch();
    let agents = format!("v1;{now};3600;lead:{word}:working:{lead};bob:idle:working:{bob}");
    assert!(
        r.tmux(&["set-option", "-t", "one", "@ae_agents", &agents])
            .0
    );
}

fn restored(tag: &str) -> Rig {
    let r = crashed(tag);
    assert_eq!(
        r.run(&["next"], "down").code,
        Some(1),
        "only running sessions"
    );
    let out = r.run(&["--no-attach"], "restore");
    let report = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.code, Some(0), "{report}");
    assert!(report.contains("one has open requests: lead 1"), "{report}");
    observe(&r, "idle");
    r
}

#[test]
fn the_app_names_the_debtor_and_the_sender_after_a_restart() {
    let r = restored("kseat");
    let (pane, rc) = app(&r);
    let marked = |s: &str| {
        let sidebar = s
            .lines()
            .filter_map(|row| row.split_once('│').map(|(left, _)| left))
            .collect::<Vec<_>>()
            .join("\n");
        sidebar
            .split_once("open ask from bob")
            .is_some_and(|(prior, _)| prior.contains("lead") && !prior.contains("bob"))
    };
    r.wait(&pane, "the open ask at its owner", marked);
    observe(&r, "busy");
    r.wait(&pane, "working on it", |s| s.contains("bob") && !marked(s));
    observe(&r, "idle");
    r.wait(&pane, "idle again", marked);
    request(&r, "reply", 1, Timestamp::now().epoch());
    request(&r, "ask", 2, Timestamp::now().epoch());
    r.wait(&pane, "only a new ask", |s| s.contains("bob") && !marked(s));
    assert_eq!(r.quit(&pane, &rc), "0");
}

fn next(r: &Rig, line: Option<&str>) {
    let out = r.run(&["next"], "next");
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.code,
        Some(i32::from(line.is_none())),
        "{said} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(said, line.unwrap_or_default());
}

#[test]
fn next_names_the_idle_owner_until_the_reply_but_skips_a_new_ask() {
    let r = restored("kask");
    observe(&r, "busy");
    next(&r, None);
    observe(&r, "idle");
    next(&r, Some(ASK));
    request(&r, "reply", 1, Timestamp::now().epoch());
    next(&r, None);
    request(&r, "ask", 2, Timestamp::now().epoch());
    next(&r, None);
}

#[test]
fn next_keeps_a_human_question_ahead_of_the_debt() {
    let r = restored("kpriority");
    next(&r, Some(ASK));
    let dir = r.dir("one");
    let draft = dir.join("console.draft");
    std::fs::write(&draft, "@bob unsent").expect("unsent line");
    next(&r, Some("one  attn:unsent  rank:0  bob\n"));
    std::fs::remove_file(draft).expect("line discarded");
    let meta = ae::meta::Meta::read(&dir).expect("meta");
    let uuid = meta.session_id().expect("uuid");
    let now = Timestamp::now();
    let row = format!(
        concat!(
            r#"{{"ts":"{now}","action":"state","actor":"bob","actor_slot":"worker.0","#,
            r#""actor_session":"one","actor_session_id":"{uuid}","#,
            r#""ref":"waiting-user","summary":"Which port?"}}"#
        ),
        now = now,
        uuid = uuid,
    );
    ae::store::open(&dir)
        .append_event(&format!("{row}\n"))
        .expect("human question");
    next(
        &r,
        Some("one  attn:waiting-user  rank:4  bob  Which port?\n"),
    );
}
