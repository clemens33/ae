//! codexfollow171 (#171 C3). `/new` and `/resume` of Codex 0.180.0 keep the pane and change the
//! thread: the pinned pane title names the new one at once, and the rollout of a new chat appears
//! with its first turn (measured 1 January 2027).
//!
//! ae records the new chat for the seat when exactly one chat of the person in the work folder of
//! the seat fits the title. First it takes back what waits for the old chat, and it never types
//! that into the new one. The title is pinned, and followed, while `direct` or `hookstate` is on.
//! A title that names no thread, as of a seat started before the pin, changes nothing.

use std::thread::sleep;

use ae::time::Timestamp;

use super::codexchild171_spec::{id_at, now_ms, sub_agent, title_of};
use super::*;

/// The value of the meta row `key`, or nothing.
fn meta_row(bench: &Bench, key: &str) -> String {
    let meta = fs::read_to_string(bench.rig.dir(bench.session).join("meta")).unwrap_or_default();
    let found = meta
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='));
    found.unwrap_or_default().to_owned()
}

/// The conversation that the session records for the worker.
fn recorded(bench: &Bench) -> String {
    meta_row(bench, &format!("harness_session.{SLOT}"))
}

/// A folder as Codex writes it: resolved.
fn resolved(folder: &Path) -> PathBuf {
    fs::canonicalize(folder).unwrap_or_else(|why| panic!("SETUP: {}: {why}", folder.display()))
}

/// The rollout of the chat `thread` of the person in the day folder of its birth, as the client
/// writes it: the head with the folder and the source, then the developer text with the launch
/// marker.
fn write_chat(bench: &Bench, thread: &str, folder: &Path, launch: &str) {
    let born = u64::from_str_radix(&thread.replace('-', "")[..12], 16).unwrap_or_default();
    let at = Timestamp::from_epoch(i64::try_from(born / 1000).unwrap_or_default()).to_string();
    let day = bench.home.join("sessions").join(at[..10].replace('-', "/"));
    assert!(fs::create_dir_all(&day).is_ok(), "SETUP: a day");
    let rows = format!(
        "{{\"timestamp\":\"{at}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{thread}\",\"cwd\":\"{}\",\"thread_source\":\"user\"}}}}\n\
         {{\"timestamp\":\"{at}\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch}\"}}]}}}}\n",
        folder.display()
    );
    let name = format!("rollout-{}-{thread}.jsonl", at[..19].replace(':', "-"));
    assert!(fs::write(day.join(name), rows).is_ok(), "SETUP: {thread}");
}

/// The marker of this start of the worker.
fn launch_of(bench: &Bench) -> String {
    meta_row(bench, &format!("launch_id.{SLOT}"))
}

/// A new chat of the person in the work folder of the worker, shown by the title.
pub(super) fn switched(bench: &Bench, tail: &str) -> String {
    let thread = id_at(now_ms(), tail);
    let folder = resolved(&bench.rig.project);
    write_chat(bench, &thread, &folder, &launch_of(bench));
    bench.title(&title_of(&thread));
    thread
}

/// Whether the journal has a `direct-cleanup` row for the lead that says `result` about the request
/// `id`.
fn cleanup_said(bench: &Bench, result: &str, id: &str) -> bool {
    bench.journal().lines().any(|row| {
        row.contains("\"action\":\"direct-cleanup\"")
            && row.contains("\"target\":\"lead\"")
            && row.contains(result)
            && row.contains(id)
    })
}

/// Kills: a follow without a file, a follow that never asks again, a record without the old id, a
/// message that stays to run unseen, and one that reaches the new chat.
#[test]
fn codexfollow171_the_new_chat_is_followed_once_its_file_exists() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollow");
    let id = bench.ask("for the old chat");
    assert_eq!(bench.queue().len(), 1, "SETUP: the message waits");
    let new = id_at(now_ms(), "7c1c-8ddd-eeeeeeeeeeee");
    bench.title(&title_of(&new));
    let _watchdog = bench.watch();
    sleep(Duration::from_secs(4));
    assert_eq!(recorded(&bench), bench.thread, "no file, no follow");
    assert_eq!(bench.queue().len(), 1, "the message waits without a follow");
    let folder = resolved(&bench.rig.project);
    write_chat(&bench, &new, &folder, &launch_of(&bench));
    bench.until("the new chat is recorded", || recorded(&bench) == new);
    let prior = meta_row(&bench, &format!("harness_session_prior.{SLOT}"));
    assert!(prior.contains(&bench.thread), "the old id is kept: {prior}");
    bench.until("the journal tells it", || {
        bench
            .journal()
            .contains("\"action\":\"session-id-replaced\"")
    });
    bench.until("the old chat keeps no row of ae", || {
        bench.queue().is_empty()
    });
    bench.until("the lead hears it", || {
        cleanup_said(&bench, "not delivered", &id)
    });
    // The row for the lead comes before the request is retired.
    bench.until("the ask is closed", || !bench.request(&id).0);
    assert_eq!(bench.adds().len(), 1, "nothing is added again");
    assert!(!bench.typed("for the old chat"), "nor typed");
    bench.mark("window", "open");
    bench.send("for the new chat").outcome("sent");
    let last = bench.calls().into_iter().rfind(|call| call.1 == ADD);
    let to = last.and_then(|call| call.2.get_str("threadId").map(str::to_owned));
    assert_eq!(to, Some(new), "the queue of the new chat");
}

/// Kills: "not delivered" for a row that stays, and silence about a row that is gone without an
/// arrival, which the old chat may still run off screen.
#[test]
fn codexfollow171_what_may_still_run_is_named() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollowmay");
    let stuck = bench.ask("STUCK in the old chat");
    let gone = bench.ask("taken off the queue");
    assert_eq!(bench.queue().len(), 2, "SETUP: both wait");
    // The old chat took the second one and has written no row of it yet.
    let queue = fs::read_dir(bench.home.join("queue"));
    for row in queue.into_iter().flatten().flatten() {
        let text = fs::read_to_string(row.path()).unwrap_or_default();
        if text.contains("taken off the queue") {
            assert!(fs::remove_file(row.path()).is_ok(), "SETUP: the row goes");
        }
    }
    assert_eq!(bench.queue().len(), 1, "SETUP: one row is gone");
    let new = switched(&bench, "7c2c-8ddd-eeeeeeeeeeee");
    let _watchdog = bench.watch();
    bench.until("the new chat is recorded", || recorded(&bench) == new);
    for id in [&stuck, &gone] {
        bench.until("the lead hears it", || {
            cleanup_said(&bench, "may still arrive", id)
        });
        assert!(bench.request(id).0, "{id} stays open");
        assert!(!cleanup_said(&bench, "not delivered", id), "{id}");
    }
    assert_eq!(bench.adds().len(), 2, "nothing is added again");
    assert!(!bench.typed("in the old chat") && !bench.typed("taken off the queue"));
}

/// A send that saw the chat change took its own message back. The follow must not call it
/// uncertain.
///
/// Kills: a cleanup that reads every message of the old chat without an arrival as one that may
/// still run.
#[test]
fn codexfollow171_a_message_that_its_send_took_back_is_not_named_again() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollowback");
    let new = id_at(now_ms(), "7cbc-8ddd-eeeeeeeeeeee");
    let folder = resolved(&bench.rig.project);
    write_chat(&bench, &new, &folder, &launch_of(&bench));
    bench.switch_at("on-add", &title_of(&new));
    let said = bench.send("taken back by its own send");
    assert!(said.text().contains("withdrew"), "SETUP: {said:?}");
    assert!(bench.queue().is_empty(), "SETUP: nothing waits");
    let _watchdog = bench.watch();
    bench.until("the new chat is recorded", || recorded(&bench) == new);
    let journal = bench.journal();
    assert!(!journal.contains("may still arrive"), "{journal}");
}

/// Kills: a stop that keeps the old chat, so the next start resumes it.
#[test]
fn codexfollow171_a_stop_right_after_the_switch_resumes_the_new_chat() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollowstop");
    let new = switched(&bench, "7c3c-8ddd-eeeeeeeeeeee");
    bench.stop();
    assert_eq!(recorded(&bench), new, "the stop records the visible chat");
    bench.start();
    bench.until("the second start", || bench.log("argv").len() == 2);
    let argv = bench.log("argv");
    assert!(
        argv[1].contains(&new) && !argv[1].contains(&bench.thread),
        "{argv:?}"
    );
}

/// Kills: a follow into the view of a sub-agent, into a chat of another folder, and into one of two
/// chats that the title does not tell apart.
#[test]
fn codexfollow171_a_title_that_fits_no_one_chat_changes_nothing() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollownone");
    let _watchdog = bench.watch();
    let kept = |what: &str| {
        sleep(Duration::from_secs(4));
        assert_eq!(recorded(&bench), bench.thread, "{what}");
    };
    let (child, _) = sub_agent(&bench);
    bench.title(&title_of(&child));
    kept("the view of a sub-agent");
    let elsewhere = id_at(now_ms(), "7c4c-8ddd-eeeeeeeeeeee");
    let launch = launch_of(&bench);
    write_chat(&bench, &elsewhere, &resolved(&bench.rig.scratch), &launch);
    bench.title(&title_of(&elsewhere));
    kept("a chat of another folder");
    let first = id_at(now_ms(), "7c5c-8ddd-eeeee0000001");
    let second = format!("{}0000002", &first[..29]);
    let folder = resolved(&bench.rig.project);
    write_chat(&bench, &first, &folder, &launch);
    write_chat(&bench, &second, &folder, &launch);
    bench.title(&title_of(&first));
    kept("two chats behind one title");
    assert!(!bench.journal().contains("session-id-replaced"));
    // The control: this watchdog follows a title that fits one chat.
    let one = switched(&bench, "7c6c-8ddd-eeeeeeeeeeee");
    bench.until("the one chat is recorded", || recorded(&bench) == one);
}

/// `/resume` of an older chat: it began days ago, under another start, and the title names it at
/// once.
///
/// Kills: a follow that wants the marker of this start, or the folder of today.
#[test]
fn codexfollow171_an_older_chat_that_is_resumed_is_followed() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollowold");
    let born = now_ms() - 3 * 24 * 60 * 60 * 1000;
    let old = id_at(born, "7cac-8ddd-eeeeeeeeeeee");
    let folder = resolved(&bench.rig.project);
    write_chat(
        &bench,
        &old,
        &folder,
        "019a0000-0000-7000-8000-000000000000",
    );
    bench.title(&title_of(&old));
    let _watchdog = bench.watch();
    bench.until("the older chat is recorded", || recorded(&bench) == old);
}

/// Kills: a follow, or a look for one, while both switches are off, by the watchdog or at a stop.
#[test]
fn codexfollow171_with_the_switches_off_the_record_stays() {
    if skip() {
        return;
    }
    let mut bench = Bench::profile("cxfollowoff", "off");
    bench.bind();
    switched(&bench, "7c8c-8ddd-eeeeeeeeeeee");
    {
        let _watchdog = bench.watch();
        sleep(Duration::from_secs(5));
    }
    bench.stop();
    assert_eq!(recorded(&bench), bench.thread);
    assert_eq!(
        meta_row(&bench, &format!("harness_session_prior.{SLOT}")),
        ""
    );
    assert!(!bench.journal().contains("session-id-replaced"));
    assert!(bench.calls().is_empty(), "no server is asked");
}

#[test]
fn codexfollow171_hookstate_alone_follows_too() {
    if skip() {
        return;
    }
    let mut bench = Bench::profile("cxfollowhooks", "hooks");
    bench.bind();
    let new = switched(&bench, "7c9c-8ddd-eeeeeeeeeeee");
    let _watchdog = bench.watch();
    bench.until("the new chat is recorded", || recorded(&bench) == new);
}

/// Kills: a pin that only the queue switch makes, and one over a title that the person chose.
#[test]
fn codexfollow171_hookstate_alone_pins_the_title() {
    if skip() {
        return;
    }
    for (name, mode) in [("cxpinhooks", "hooks"), ("cxpinown", "ownhooks")] {
        let bench = Bench::carried(name, mode);
        let argv = bench.log("argv").join(" ");
        assert!(argv.contains("explain terminal_title"), "{argv}");
        let pinned = argv.contains(r#"tui.terminal_title=["session-id"]"#);
        assert_eq!(pinned, mode == "hooks", "{name}: {argv}");
    }
}

/// The source of the published state of the worker, and the time of the document.
fn published(bench: &Bench) -> Option<(String, u64)> {
    let file = bench.rig.dir(bench.session).join("hookstate.json");
    let document = parse(fs::read_to_string(file).ok()?.trim()).ok()?;
    let source = document.get("seats")?.get(SLOT)?.get_str("source")?;
    let at = match document.get("at")? {
        Value::Num(at) => u64::try_from(*at).ok()?,
        Value::Raw(at) => at.parse().ok()?,
        _ => return None,
    };
    Some((source.to_owned(), at))
}

/// Kills: a published state that still reads the file of a chat left behind, and one that drops the
/// file of a seat whose title names no thread.
#[test]
fn codexfollow171_the_published_state_leaves_the_file_of_a_chat_left_behind() {
    if skip() {
        return;
    }
    // Only `hookstate`: a seat of before this start had no pin.
    let mut bench = Bench::profile("cxfollowfile", "hooks");
    bench.bind();
    let at = Timestamp::now().to_string();
    let turn = "01a2c754-e794-7c73-961e-000000000001";
    let started = format!(
        r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"task_started","turn_id":"{turn}","root_turn_id":"{turn}","turn_attribution":{{"turn_id":"{turn}","root_turn_id":"{turn}","parent_turn_id":null}}}}}}"#
    );
    let rows = fs::read_to_string(&bench.rollout).unwrap_or_default();
    let written = fs::write(&bench.rollout, format!("{rows}{started}\n"));
    assert!(written.is_ok(), "SETUP: a turn that runs");
    bench.show("", "", WORKING, RUNS);
    let _watchdog = bench.watch();
    let said = |by: &str| published(&bench).is_some_and(|(source, _)| source == by);
    bench.until("the file speaks", || said("file"));
    // A title from before the pin: the file stays.
    let then = published(&bench).map_or(0, |(_, at)| at);
    bench.title("myproject");
    bench.until("two cycles later", || {
        published(&bench).is_some_and(|(_, at)| at > then + 2_500)
    });
    assert!(said("file"), "{:?}", published(&bench));
    // `/new`: the title names a chat that has no file yet, and the old file still runs.
    bench.title(&title_of(&id_at(now_ms(), "7c7c-8ddd-eeeeeeeeeeee")));
    bench.until("the screen speaks", || said("screen"));
    bench.title(&title_of(&bench.thread));
    bench.until("the file speaks again", || said("file"));
}

/// Wait for `count` more published documents: each one ends a whole cycle of the watchdog.
fn cycles(bench: &Bench, count: usize) {
    for _ in 0..count {
        let last = published(bench).map(|(_, at)| at);
        bench.until("one more cycle", || {
            published(bench).is_some_and(|(_, at)| Some(at) != last)
        });
    }
}

/// Two Codex seats sit in one folder, and a person picks in one window the chat that the other seat
/// records and has open.
///
/// Kills: one chat in the record of two seats, and a look for it that writes about the waiting
/// message again on every cycle.
#[test]
fn codexfollow171_a_chat_that_another_seat_records_is_not_taken() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxfollowtwo");
    let words = ["peer2", "--using", "peerp", "--", "wait"];
    let spawn = helper(&bench.rig.dir(bench.session).join("spawn"));
    let spawned = Said::of(&mut bench.outside(spawn, &words));
    assert_eq!(spawned.code, Some(0), "SETUP: a second seat: {spawned:?}");
    bench.until("the second seat runs", || bench.log("starts").len() == 2);
    let folder = resolved(&bench.rig.project);
    let launch = meta_row(&bench, "launch_id.spawned.1");
    let own = id_at(now_ms(), "7cda-8ddd-eeeeeeeeeeee");
    write_chat(&bench, &own, &folder, &launch);
    let out = ae()
        .env("HOME", &bench.rig.scratch)
        .arg(ae::cli::REGISTER_SID)
        .arg(bench.rig.dir(bench.session))
        .args(["spawned.1", &own])
        .output()
        .unwrap_or_else(|why| panic!("the handshake runs: {why}"));
    assert!(out.status.success(), "SETUP: the handshake: {out:?}");
    let pane = bench.pane("peer2");
    let shows = |thread: &str| {
        let title = title_of(thread);
        let set: [&str; 5] = ["select-pane", "-t", &pane, "-T", &title];
        assert!(bench.rig.tmux(&set).0, "SETUP: a title");
    };
    shows(&own);
    // A message waits in the chat of the second seat, and its row is taken without an arrival yet.
    let said = bench.run("ask", &["peer2", "for the second seat"], "lead");
    assert_eq!(said.code, Some(0), "SETUP: the ask: {said:?}");
    let id = said
        .out
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    assert!(ae::tracked::is_request_id(&id), "SETUP: an id: {said:?}");
    assert_eq!(bench.queue().len(), 1, "SETUP: the message waits");
    let queue = fs::read_dir(bench.home.join("queue"));
    for row in queue.into_iter().flatten().flatten() {
        assert!(fs::remove_file(row.path()).is_ok(), "SETUP: the row goes");
    }
    let one = switched(&bench, "7cea-8ddd-eeeeeeeeeeee");
    // `hookstate` on top, so that the watchdog publishes a document at the end of each cycle.
    let config = fs::read_to_string(&bench.rig.config).unwrap_or_default();
    let both = config.replacen("direct = on", "direct = on\nhookstate = on", 1);
    let written = fs::write(&bench.rig.config, &both);
    assert!(both != config && written.is_ok(), "SETUP: both switches");
    let _watchdog = bench.watch();
    bench.until("the first seat is followed", || recorded(&bench) == one);
    let known = bench.journal().len();
    shows(&one);
    // Four documents: at least three cycles looked at the second seat after its title changed.
    cycles(&bench, 4);
    assert_eq!(
        meta_row(&bench, "harness_session.spawned.1"),
        own,
        "one chat, one seat"
    );
    assert_eq!(meta_row(&bench, "harness_session_prior.spawned.1"), "");
    assert_eq!(recorded(&bench), one, "the first seat keeps its record");
    let journal = bench.journal();
    for word in [&id, &one] {
        let rows = journal[known..].lines().filter(|row| row.contains(word));
        assert!(rows.count() <= 1, "again on every cycle: {journal}");
    }
    // The control: this watchdog follows the second seat into a chat that no seat records.
    let next = id_at(now_ms(), "7cfa-8ddd-eeeeeeeeeeee");
    write_chat(&bench, &next, &folder, &launch);
    shows(&next);
    bench.until("the second seat is followed", || {
        meta_row(&bench, "harness_session.spawned.1") == next
    });
}
