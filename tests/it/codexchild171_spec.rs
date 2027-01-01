//! codexchild171 (#171 C2). Codex 0.180.0 shows the thread of a sub-agent in the same pane: the
//! pane title then names that thread, and typed words go to it (measured 1 January 2027).
//!
//! While the title names a sub-agent, ae puts nothing into the pane and nothing into a queue. It
//! holds a message like one for a busy seat, so the message goes out when the main chat is back,
//! and its words name the sub-agent. Interrupt is refused. ae keeps the conversation id. A title
//! that names another chat of the person keeps today's behaviour, and so does a seat whose title
//! ae does not pin. A look that read the head answers for a title until the title changes. A look
//! that found none is asked again.

use std::process::Stdio;
use std::thread::sleep;

use ae::time::Timestamp;

use super::*;

const DAY: u64 = 24 * 60 * 60;

pub(super) fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or_default()
    })
}

/// A thread id of the time `born`, as codex 0.180.0 makes them.
pub(super) fn id_at(born: u64, tail: &str) -> String {
    let hex = format!("{born:012x}");
    format!("{}-{}-{tail}", &hex[..8], &hex[8..])
}

/// What the pane title shows for `thread` with the pin of ae.
pub(super) fn title_of(thread: &str) -> String {
    format!("{}...", &thread[..29])
}

/// A rollout in the folder of the day on which `born` lies, with this head and no more rows than
/// `rows`.
fn rollout(bench: &Bench, thread: &str, born: u64, head: &str, rows: &str) -> PathBuf {
    let then = Timestamp::from_epoch(i64::try_from(born / 1000).unwrap_or_default()).to_string();
    let day = bench
        .home
        .join("sessions")
        .join(then[..10].replace('-', "/"));
    assert!(fs::create_dir_all(&day).is_ok(), "SETUP: a day");
    let stamp = then[..19].replace(':', "-");
    let file = day.join(format!("rollout-{stamp}-{thread}.jsonl"));
    let head = format!(
        "{{\"timestamp\":\"{then}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{thread}\",\"cwd\":\"{}\"{head}}}}}\n",
        bench.rig.project.display()
    );
    assert!(fs::write(&file, head + rows).is_ok(), "SETUP: {thread}");
    file
}

/// [`Bench::bind`] for a conversation that began `days` ago, so its sub-agents are younger. The
/// seat is as old as its conversation.
fn bound_since(bench: &mut Bench, days: u64) {
    let born = now_ms() - days * DAY * 1000;
    bench.thread = id_at(born, "7da2-b14e-2f2efe68f5b5");
    let meta = fs::read_to_string(bench.rig.dir(bench.session).join("meta")).unwrap_or_default();
    let key = format!("launch_id.{SLOT}=");
    let launch = meta.lines().find_map(|line| line.strip_prefix(&key));
    let launch = launch.unwrap_or_else(|| panic!("SETUP: a launch id: {meta}"));
    // Capture takes no conversation that began before the launch of the seat.
    let floor = (born / 1000 - 60).to_string();
    let row = format!("capture_floor.{SLOT}");
    let older = ae::meta::rewrite(&bench.rig.dir(bench.session), &row, Some(&floor));
    assert!(older.is_ok(), "SETUP: an older seat: {older:?}");
    let at = Timestamp::from_epoch(i64::try_from(born / 1000).unwrap_or_default());
    let marker = format!(
        "{{\"timestamp\":\"{at}\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch}\"}}]}}}}\n"
    );
    let thread = bench.thread.clone();
    bench.rollout = rollout(bench, &thread, born, r#","thread_source":"user""#, &marker);
    let out = ae()
        .env("HOME", &bench.rig.scratch)
        .arg(ae::cli::REGISTER_SID)
        .arg(bench.rig.dir(bench.session))
        .args([SLOT, &thread])
        .output()
        .unwrap_or_else(|why| panic!("the handshake runs: {why}"));
    assert!(out.status.success(), "SETUP: the handshake: {out:?}");
    bench.title(&title_of(&thread));
}

/// A sub-agent of the conversation of the worker that began now, as codex writes its head.
pub(super) fn sub_agent(bench: &Bench) -> (String, PathBuf) {
    let born = now_ms();
    let thread = id_at(born, "7aaa-8bbb-cccccccccccc");
    let main = &bench.thread;
    let head = format!(
        r#","session_id":"{main}","parent_thread_id":"{main}","thread_source":"subagent","source":{{"subagent":{{"thread_spawn":{{"parent_thread_id":"{main}","depth":1}}}}}}"#
    );
    let file = rollout(bench, &thread, born, &head, "");
    (thread, file)
}

/// `send` to the worker in the background, ready to wait `seconds` for it.
fn sending(bench: &Bench, words: &str, seconds: &str) -> OwnedChild {
    let mut send = bench.inside("send", &[PEER, words], "lead");
    send.env("AE_SEND_DEFER_SEC", seconds);
    send.stdout(Stdio::piped());
    send.stderr(Stdio::piped());
    send.spawn()
        .unwrap_or_else(|why| panic!("the send runs: {why}"))
}

fn ended(send: OwnedChild) -> Said {
    let output = send.wait_with_output();
    Said::read(&output.unwrap_or_else(|why| panic!("the send ends: {why}")))
}

/// The words of `said` name the sub-agent that the pane shows.
#[track_caller]
fn names_the_sub_agent(said: &Said, more: &str) {
    let text = said.text().to_lowercase();
    assert!(
        text.contains("sub-agent") && text.contains(more),
        "{said:?}"
    );
}

/// What the window took since `before`, without the probe that this adds. The stand-in holds a lone
/// Escape until another byte follows, so a byte of the test goes behind it.
fn taken_since(bench: &Bench, before: &[String]) -> Vec<String> {
    let probe = ["send-keys", "-t", &bench.pane(PEER), "-l", "--", "~"];
    assert!(bench.rig.tmux(&probe).0, "SETUP: the probe");
    let arrived = |key: &String| key.starts_with("key ") && key.ends_with(" 7e");
    bench.until("the probe arrives", || {
        bench.keys()[before.len()..].iter().any(arrived)
    });
    let mut new = bench.keys().split_off(before.len());
    new.retain(|key| !arrived(key));
    new
}

#[test]
fn codexchild171_a_send_waits_out_the_child_view_and_reaches_the_main_chat() {
    if skip() {
        return;
    }
    let mut bench = Bench::unbound("cxchildwait");
    bound_since(&mut bench, 3);
    bench.mark("window", "open");
    let (child, _) = sub_agent(&bench);
    bench.title(&title_of(&child));
    let before = bench.keys();
    let mut send = sending(&bench, "held for the main chat", "30");
    sleep(Duration::from_secs(4));
    assert!(
        send.try_wait().is_ok_and(|done| done.is_none()),
        "the send waits"
    );
    assert!(bench.adds().is_empty(), "no queue row in a child view");
    assert_eq!(bench.keys(), before, "no key in a child view");
    bench.title(&title_of(&bench.thread));
    ended(send).outcome("sent");
    assert_eq!(bench.adds().len() + bench.turns(), 1, "{:?}", bench.keys());
}

#[test]
fn codexchild171_a_child_view_that_stays_takes_no_key_and_no_queue_row() {
    if skip() {
        return;
    }
    // An idle child, and a child that runs a turn over an empty box.
    for (name, screen) in [("cxchildidle", None), ("cxchildbusy", Some(WORKING))] {
        let bench = Bench::new(name);
        let (child, _) = sub_agent(&bench);
        if let Some(screen) = screen {
            bench.show("", "", screen, RUNS);
        }
        bench.title(&title_of(&child));
        let before = bench.keys();
        let said = ended(sending(&bench, "not for the sub-agent", "2"));
        assert!(said.text().contains("ABANDONED"), "{name}: {said:?}");
        names_the_sub_agent(&said, "");
        assert!(
            bench.adds().is_empty() && bench.queue().is_empty(),
            "{name}: {said:?}"
        );
        assert_eq!(bench.keys(), before, "{name}: no key");
        let meta = fs::read_to_string(bench.rig.dir(name).join("meta")).unwrap_or_default();
        let kept = format!("harness_session.{SLOT}={}", bench.thread);
        assert!(meta.lines().any(|line| line == kept), "{name}: {meta}");
        assert!(!bench.journal().contains("session-id-replaced"), "{name}");
    }
}

#[test]
fn codexchild171_interrupt_presses_nothing_in_a_child_view() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxchildstop");
    let (child, _) = sub_agent(&bench);
    bench.title(&title_of(&child));
    let before = bench.keys();
    let bare = bench.run("interrupt", &[PEER], "lead");
    let new = taken_since(&bench, &before);
    assert_eq!(
        new,
        Vec::<String>::new(),
        "no Escape into a child view: {bare:?}"
    );
    names_the_sub_agent(&bare, "main chat");
    assert_ne!(bare.code, Some(0), "a refusal: {bare:?}");
    let before = bench.keys();
    let mut words = bench.inside("interrupt", &[PEER, "stop that"], "lead");
    let said = Said::of(words.env("AE_SEND_DEFER_SEC", "2"));
    let new = taken_since(&bench, &before);
    assert_eq!(new, Vec::<String>::new(), "nor with words: {said:?}");
    names_the_sub_agent(&said, "main chat");
    assert_ne!(said.code, Some(0), "a refusal: {said:?}");
    assert!(bench.adds().is_empty(), "{said:?}");
    // The same Escape arrives in the main chat, so the stand-in would have recorded it.
    bench.title(&title_of(&bench.thread));
    let before = bench.keys();
    let main = bench.run("interrupt", &[PEER], "lead");
    let new = taken_since(&bench, &before);
    assert!(
        new.iter().any(|key| key.ends_with(" 1b")),
        "{new:?} {main:?}"
    );
}

#[test]
fn codexchild171_another_chat_of_the_person_still_gets_the_words() {
    if skip() {
        return;
    }
    // A chat of the person with a rollout of its own: today's behaviour, not a sub-agent.
    let bench = Bench::new("cxchildother");
    let born = now_ms() - DAY * 1000;
    let other = id_at(born, "7bbb-8ccc-dddddddddddd");
    rollout(&bench, &other, born, r#","thread_source":"user""#, "");
    bench.title(&title_of(&other));
    bench.send("into the visible chat").outcome("sent");
    assert!(bench.adds().is_empty(), "{:?}", bench.keys());
    assert_eq!(bench.turns(), 1, "{:?}", bench.keys());
}

#[test]
fn codexchild171_without_the_pin_of_ae_nothing_changes() {
    if skip() {
        return;
    }
    // ae pins the title while the queue is on. With the switch off, a title that a person pinned
    // alone keeps today's behaviour.
    let mut bench = Bench::profile("cxchildoff", "off");
    bench.bind();
    let (child, _) = sub_agent(&bench);
    bench.title(&title_of(&child));
    bench.send("typed as before").outcome("sent");
    assert_eq!(bench.turns(), 1, "{:?}", bench.keys());
}

#[test]
fn codexchild171_one_look_answers_for_a_title_that_stays() {
    if skip() {
        return;
    }
    let bench = Bench::new("cxchildonce");
    let (child, file) = sub_agent(&bench);
    bench.title(&title_of(&child));
    let before = bench.keys();
    let mut send = sending(&bench, "one look", "30");
    sleep(Duration::from_secs(4));
    // The title does not change, so ae does not look for its rollout again.
    assert!(
        fs::remove_file(&file).is_ok(),
        "SETUP: the rollout of the sub-agent"
    );
    sleep(Duration::from_secs(4));
    assert!(
        send.try_wait().is_ok_and(|done| done.is_none()),
        "the send waits"
    );
    assert_eq!(bench.keys(), before, "no key in a child view");
    assert!(bench.adds().is_empty());
    bench.title(&title_of(&bench.thread));
    ended(send).outcome("sent");
}

/// [`WORKING`] without its status row: an idle box.
fn idle() -> &'static str {
    WORKING.split_once('\n').map_or("", |(_, rest)| rest)
}

/// `send` from a shell outside ae in the background, ready to wait `seconds`. No seat sends it, so
/// there is no queue for it and it waits for the box.
fn from_outside(bench: &Bench, words: &str, seconds: &str) -> OwnedChild {
    let verb = bench.rig.dir(bench.session).join("send");
    let mut send = bench.outside(helper(&verb), &[PEER, words]);
    send.env("AE_SEND_DEFER_SEC", seconds);
    send.stdout(Stdio::piped());
    send.stderr(Stdio::piped());
    send.spawn()
        .unwrap_or_else(|why| panic!("the send runs: {why}"))
}

/// Kills: a look that found no file of the thread, kept as "no sub-agent" while the title stays.
#[test]
fn codexchild171_a_look_that_found_nothing_is_asked_again() {
    if skip() {
        return;
    }
    let mut bench = Bench::unbound("cxchildlate");
    bound_since(&mut bench, 3);
    bench.mark("window", "open");
    let (child, file) = sub_agent(&bench);
    let away = bench.home.join("away.jsonl");
    assert!(
        fs::rename(&file, &away).is_ok(),
        "SETUP: no file of the thread yet"
    );
    // The words of the person stand in the box, before and after the file arrives.
    bench.show("", DRAFT, idle(), DRAFT);
    bench.title(&title_of(&child));
    let before = bench.keys();
    let mut send = from_outside(&bench, "late head", "40");
    sleep(Duration::from_secs(4));
    assert!(
        send.try_wait().is_ok_and(|done| done.is_none()),
        "SETUP: the draft holds the send"
    );
    assert!(fs::rename(&away, &file).is_ok(), "SETUP: the file arrives");
    sleep(Duration::from_secs(1));
    // The box is empty now, and the view still shows the sub-agent.
    bench.show("", "", idle(), "Ask");
    sleep(Duration::from_secs(5));
    assert!(
        send.try_wait().is_ok_and(|done| done.is_none()),
        "the send waits"
    );
    assert_eq!(bench.keys(), before, "no key in a child view");
    assert!(bench.adds().is_empty());
    bench.title(&title_of(&bench.thread));
    ended(send).outcome("sent");
    assert!(bench.typed("late head"));
}
