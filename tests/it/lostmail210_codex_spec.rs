//! FROZEN ACCEPTANCE (slice lostmail210, contract A): the sender of a message that ae itself takes
//! back from the queue of Codex hears it.
//!
//! ORACLE: contract A and the ruling of 2 January 2027. Codex is covered too: ae deletes its own rows
//! after `/new` and before a resume, and the sender had heard `queued`. A row that may still arrive
//! gives no notice of a loss. The start of a client never waits for a notice.
//!
//! The sender is a worker, because the row in the journal has always gone to the lead. It runs the
//! fake Claude of `claude_direct_spec.rs`, which records each turn. The bench is that of
//! `direct_spec.rs`.

use std::thread::sleep;

use super::codexfollow171_spec::switched;
use super::*;
use crate::session_launch::claude_direct_spec::CLAUDE;
use crate::session_launch::claude_direct_spec::lostmail210_spec::{notices, ran, says_send_again};

const KID: &str = "kid";
/// Another writer of the journal: it has the lock when this command ends, and half a second longer. ae
/// waits two seconds at most for such a writer.
const WRITER: &str = "open(my $lock, '>>', $ARGV[0]) or die $!; flock($lock, LOCK_EX) or die $!; \
    exit 0 if fork() // die $!; close($_) for (*STDIN, *STDOUT, *STDERR); select(undef, undef, undef, 0.5);";

/// A bench with one more worker, which sends the messages.
fn with_kid(session: &'static str) -> Bench {
    let bench = Bench::new(session);
    let native = bench.rig.scratch.join("tools/claude");
    let body = CLAUDE.replacen("/usr/bin/perl", &native.display().to_string(), 1);
    let file = bench.rig.bin.join("claude");
    assert!(fs::write(&file, body).is_ok(), "SETUP: the client of {KID}");
    crate::warm::script(&file);
    let spawn = helper(&bench.rig.dir(session).join("spawn"));
    let words = [KID, "--using", "leadp", "--", "its task"];
    let said = Said::of(&mut bench.outside(spawn, &words));
    assert_eq!(said.code, Some(0), "SETUP: {KID}: {said:?}");
    bench
}

/// What the worker hears about its message with these `words`.
fn heard(bench: &Bench, words: &str) -> Vec<String> {
    let panes = bench.rig.panes(bench.session);
    let slot = panes.into_iter().find(|(_, _, name)| name == KID);
    let (_, slot, _) = slot.unwrap_or_else(|| panic!("SETUP: a slot of {KID}"));
    let home = bench.rig.scratch.join(".claude");
    notices(ran(&bench.rig.dir(bench.session), &slot, &home), words)
}

/// The sender hears one time that the message with these `words` was not delivered.
#[track_caller]
fn told_once(bench: &Bench, words: &str) -> String {
    let deadline = Instant::now() + Duration::from_mins(1);
    while heard(bench, words).is_empty() && Instant::now() < deadline {
        sleep(Duration::from_millis(100));
    }
    sleep(Duration::from_secs(5));
    let mut all = heard(bench, words);
    assert_eq!(all.len(), 1, "one notice about {words}: {all:?}");
    all.remove(0)
}

/// Kills: a row that only the lead can find, a request that its sender waits for, and a loss that ae
/// only guesses.
#[test]
fn lostmail210_codex_a_new_chat_tells_the_sender_of_each_row_that_ae_took_back() {
    if skip() {
        return;
    }
    let bench = with_kid("lostnew");
    let sent = bench.run("send", &[PEER, "alpha words for the old chat"], KID);
    sent.outcome("queued");
    let asked = bench.run("ask", &[PEER, "beta words for the old chat"], KID);
    let id = asked.out.lines().next().unwrap_or_default().trim();
    assert!(ae::tracked::is_request_id(id), "SETUP: an id: {asked:?}");
    let stuck = bench.run("send", &[PEER, "STUCK: gamma words"], KID);
    stuck.outcome("queued");
    assert_eq!(bench.queue().len(), 3, "SETUP: all three wait");
    switched(&bench, "7d1d-8ddd-eeeeeeeeeeee");
    let _watchdog = bench.watch();
    let notice = told_once(&bench, "alpha words");
    assert!(
        notice.contains(PEER) && says_send_again(&notice),
        "{notice}"
    );
    let notice = told_once(&bench, "beta words");
    assert!(
        notice.contains(id) && notice.contains("closed") && notice.contains("ask again"),
        "{notice}"
    );
    assert_eq!(bench.queue().len(), 1, "one row could not be removed");
    let all = heard(&bench, "gamma words");
    assert!(all.is_empty(), "it may still arrive: {all:?}");
    assert_eq!(bench.adds().len(), 3, "nothing is added again");
    assert!(!bench.typed("words"), "nor typed");
}

/// The start of the worker finds the loss, and no watchdog runs then.
///
/// Kills: a notice that only the follow of a new chat gives.
#[test]
fn lostmail210_codex_a_relaunch_tells_the_sender_too() {
    if skip() {
        return;
    }
    let bench = with_kid("lostback");
    let sent = bench.run("send", &[PEER, "delta words"], KID);
    sent.outcome("queued");
    bench.end_tool();
    let session = format!("@{}", bench.session);
    let said = Said::of(&mut bench.outside(ae(), &[&session, "relaunch", PEER]));
    assert_eq!(said.code, Some(0), "the worker is back: {said:?}");
    bench.until("its second start", || bench.log("starts").len() == 2);
    assert!(bench.queue().is_empty(), "SETUP: ae took the row back");
    let _watchdog = bench.watch();
    let notice = told_once(&bench, "delta words");
    assert!(
        notice.contains(PEER) && says_send_again(&notice),
        "{notice}"
    );
    assert!(!bench.typed("delta words"), "never typed after an add");
}

/// Another process writes to the journal at the moment in which ae takes the row back. ae cannot take
/// it back a second time, so a loss that it does not record then is lost for everybody.
///
/// Kills: a row that is deleted while its loss is dropped because the lock of the journal was held.
#[test]
fn lostmail210_codex_a_journal_that_is_in_use_hides_no_loss() {
    if skip() {
        return;
    }
    let bench = with_kid("lostlock");
    let asked = bench.run("ask", &[PEER, "epsilon words"], KID);
    let id = asked.out.lines().next().unwrap_or_default().trim();
    assert!(ae::tracked::is_request_id(id), "SETUP: an id: {asked:?}");
    assert_eq!(bench.queue().len(), 1, "SETUP: it waits");
    let journal = bench.rig.dir(bench.session).join("events.jsonl");
    let lock = ae::store::lock_path(&journal).display().to_string();
    let words = ["/usr/bin/perl", "-MFcntl=:flock", "-e", WRITER, &lock];
    bench.mark("on-delete", &words.join("\n"));
    bench.end_tool();
    let session = format!("@{}", bench.session);
    let said = Said::of(&mut bench.outside(ae(), &[&session, "relaunch", PEER]));
    assert_eq!(said.code, Some(0), "the worker is back: {said:?}");
    bench.until("its second start", || bench.log("starts").len() == 2);
    assert!(bench.queue().is_empty(), "SETUP: ae took the row back");
    let hook = bench.home.join("on-delete");
    assert!(!hook.exists(), "SETUP: the journal was in use");
    let _watchdog = bench.watch();
    let notice = told_once(&bench, "epsilon words");
    assert!(
        notice.contains(id) && notice.contains("closed") && notice.contains("ask again"),
        "{notice}"
    );
    let closed = bench
        .journal()
        .lines()
        .any(|row| row.contains("\"action\":\"retire-request\"") && row.contains(id));
    assert!(closed, "nobody waits for an answer");
}

#[path = "mentionlost218_codex_spec.rs"]
mod mentionlost218_codex_spec;
