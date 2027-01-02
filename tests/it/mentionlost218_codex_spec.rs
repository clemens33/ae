//! FROZEN ACCEPTANCE (slice mentionlost218), the Codex half: ae takes a note back from the queue of
//! Codex, and the request that the note mentions stays open.
//!
//! ORACLE: the invariant in `mentionlost218_spec.rs`. ae records such a loss on two ways: the usual
//! one, and one for a journal that is in use for longer than the two seconds ae waits for it.

use super::*;

/// The request `id` still waits: its sender sees it, and the worker owes the answer.
#[track_caller]
fn waits(bench: &Bench, id: &str) {
    for (list, agent) in [("mine", KID), ("inbox", PEER)] {
        let said = bench.run("requests", &[list], agent);
        let pending = |line: &str| line.starts_with("pending") && line.contains(id);
        assert!(said.out.lines().any(pending), "{list} of {agent}: {said:?}");
    }
}

/// A request arrives, a note about it waits, and ae starts the worker again. A new request waits too.
/// The journal is in use for `busy` seconds from the moment in which ae takes back the first row.
fn restarted(session: &'static str, busy: Option<&str>) -> (Bench, String, String) {
    let bench = with_kid(session);
    let ask = |words: &str| {
        let asked = bench.run("ask", &[PEER, words], KID);
        let id = asked.out.lines().next().unwrap_or_default().trim();
        assert!(ae::tracked::is_request_id(id), "SETUP: an id: {asked:?}");
        id.to_owned()
    };
    bench.mark("window", "open");
    let asked = ask("the question");
    assert_eq!(bench.arrived().len(), 1, "SETUP: the question arrived");
    bench.mark("window", "");
    let note = format!("[{asked}] alpha note");
    bench.run("send", &[PEER, &note], KID).outcome("queued");
    let lost = if busy.is_none() {
        ask("beta question")
    } else {
        String::new()
    };
    waits(&bench, &asked);
    if let Some(seconds) = busy {
        let writer = WRITER.replacen("0.5", seconds, 1);
        assert_ne!(writer, WRITER, "SETUP: another time");
        let journal = bench.rig.dir(bench.session).join("events.jsonl");
        let lock = ae::store::lock_path(&journal).display().to_string();
        let words = ["/usr/bin/perl", "-MFcntl=:flock", "-e", &writer, &lock];
        bench.mark("on-delete", &words.join("\n"));
    }
    bench.end_tool();
    let own = format!("@{}", bench.session);
    let said = Said::of(&mut bench.outside(ae(), &[&own, "relaunch", PEER]));
    assert_eq!(said.code, Some(0), "the worker is back: {said:?}");
    bench.until("its second start", || bench.log("starts").len() == 2);
    assert!(bench.queue().is_empty(), "SETUP: ae took the rows back");
    (bench, asked, lost)
}

/// Kills: a repair of the Claude way alone, and one after which a lost request stays open.
#[test]
fn mentionlost218_codex_a_note_that_ae_took_back_leaves_the_request_open() {
    if skip() {
        return;
    }
    let (bench, asked, lost) = restarted("mentionback", None);
    let _watchdog = bench.watch();
    let notice = told_once(&bench, "alpha note");
    assert!(
        says_send_again(&notice) && !notice.contains("ask again") && !notice.contains("closed"),
        "the request is open: {notice}"
    );
    waits(&bench, &asked);
    let mine = bench.run("requests", &["mine"], KID);
    let open = |line: &str| line.starts_with("pending") && line.contains(&lost);
    assert!(!mine.out.lines().any(open), "nobody has it: {mine:?}");
}

/// The journal is in use for longer than ae waits, so the other way records the loss. Whether the
/// sender hears of it then is not pinned.
///
/// Kills: a repair of one of the two ways.
#[test]
fn mentionlost218_codex_the_way_for_a_busy_journal_leaves_it_open_too() {
    if skip() {
        return;
    }
    let (bench, asked, _) = restarted("mentionbusy", Some("3.5"));
    let hook = bench.home.join("on-delete");
    assert!(!hook.exists(), "SETUP: the journal was in use");
    let client = bench.adds().pop().unwrap_or_default();
    let found = |row: &str| {
        row.contains("\"action\":\"direct-cleanup\"")
            && row.contains("not delivered")
            && row.contains(&client)
    };
    bench.until("a row about the loss", || {
        bench.journal().lines().any(found)
    });
    waits(&bench, &asked);
}

/// The worker opens another chat right after the add of a note. ae takes the note back at once, so its
/// sender sees a failure, and the row about it is a proved loss. This holds before the slice too.
///
/// Kills: a row that says that the note may still arrive, and one that closes the request.
#[test]
fn mentionlost218_codex_a_note_that_ae_withdraws_at_once_is_a_proved_loss() {
    if skip() {
        return;
    }
    let bench = Bench::new("mentiondraw");
    bench.mark("window", "open");
    let asked = bench.ask("the question");
    assert_eq!(bench.arrived().len(), 1, "SETUP: the question arrived");
    bench.mark("window", "");
    bench.switch_at("on-add", &format!("{}...", &OTHER_THREAD[..29]));
    let said = bench.send(&format!("[{asked}] alpha note"));
    assert!(
        said.code == Some(1) && said.err.contains("withdrew the message"),
        "SETUP: ae took it back: {said:?}"
    );
    let client = bench.adds().pop().unwrap_or_default();
    let journal = bench.journal();
    let about: Vec<&str> = journal
        .lines()
        .filter(|row| row.contains("\"action\":\"direct-cleanup\"") && row.contains(&client))
        .collect();
    assert!(
        about.len() == 1 && about[0].contains("not delivered"),
        "one row, and it is sure: {about:?}"
    );
    let (open, shown) = bench.request(&asked);
    assert!(open && !shown.contains("not delivered"), "{shown}");
}
