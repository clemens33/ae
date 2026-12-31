//! FROZEN ACCEPTANCE (slice claude-door, second part): the sender of a message that is lost late has
//! ended, or has another name by then.
//!
//! ORACLE: the ruling of 31 December 2026. The id of a session decides, never its name. A living sender
//! hears one time of its lost message, whatever it is called now. A sender counts as ended only when
//! no session has its id, and never because its record cannot be read for a moment. A proved loss
//! closes the request at the recipient, also without a sender. An uncertain delivery stays open.
//!
//! The last three tests are green on 05c6de3be. Each names the changed line that makes it red.
//!
//! The bench, the fake client and the watchdog are those of `claude_direct_spec.rs`.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::{Bench, PEER, Said, Watch, ae, list, skip};

/// The lead of the session `far` asks the worker of the bench, whose client keeps the text in its
/// queue. The id of the request, and the id of the message.
#[track_caller]
fn afar(bench: &Bench, far: &str, text: &str) -> (String, String) {
    let to = format!("@{}:{PEER}", bench.session);
    let words = ["--cross-session", &to, text];
    let asked = Said::of(bench.helper_in(far, "ask", &words, "lead").output()).id();
    let message = bench.files("held").pop().unwrap_or_default();
    assert!(!message.is_empty(), "SETUP: {text} is in the folder");
    assert!(owed(bench, &asked), "SETUP: the worker has the request");
    (asked, message)
}

/// Whether the worker still sees the request `asked` as one that it has to answer.
fn owed(bench: &Bench, asked: &str) -> bool {
    let inbox = bench.run("requests", &["inbox"], PEER).text();
    assert!(inbox.contains(asked), "SETUP: the inbox: {inbox}");
    let pending = |line: &str| line.starts_with("pending") && line.contains(asked);
    inbox.lines().any(pending)
}

/// The worker owes no answer to `asked`, and one row in its journal says so.
#[track_caller]
fn closed(bench: &Bench, asked: &str) {
    assert!(!owed(bench, asked), "a text that never arrived is owed");
    let journal = bench.rig.dir(bench.session).join("events.jsonl");
    let journal = fs::read_to_string(journal).unwrap_or_default();
    let own = |row: &&str| row.contains("\"action\":\"retire-request\"") && row.contains(asked);
    assert_eq!(journal.lines().filter(own).count(), 1, "{journal}");
}

#[track_caller]
fn public(bench: &Bench, words: &[&str]) {
    let said = Said::of(bench.outside(ae(), words).output());
    assert_eq!(said.code, Some(0), "SETUP: {words:?}: {said:?}");
}

/// RED on 845b81b27: the lost request stays open.
///
/// Kills: a request that waits for ever for a sender that is gone, and a guess about a message that
/// the client had claimed.
#[test]
fn a_lost_message_of_an_ended_session_is_owed_no_more() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorend");
    let far = "cdoorgone";
    bench.start(far);
    let (lost, _) = afar(&bench, far, "WAITS: this one is dropped");
    bench.say("drop");
    let (claimed, _) = afar(&bench, far, "WAITS: nobody knows about this one");
    public(&bench, &["end", far, "-f"]);
    bench.relaunch();
    Watch::start(&bench).cycles(3);
    closed(&bench, &lost);
    assert!(owed(&bench, &claimed), "an uncertain delivery stays open");
}

/// RED on 845b81b27: the lost request stays open.
///
/// Kills: a sender that is taken for the recipient because the recipient has its name now.
#[test]
fn a_recipient_with_the_name_of_the_ended_sender_owes_nothing() {
    if skip() {
        return;
    }
    let mut bench = Bench::new("cdoorheir");
    let far = "cdoorname";
    bench.start(far);
    let (lost, _) = afar(&bench, far, "WAITS: this one is dropped");
    public(&bench, &["end", far, "-f"]);
    public(&bench, &["rename", bench.session, far]);
    bench.session = far;
    bench.say("drop");
    Watch::start(&bench).cycles(3);
    closed(&bench, &lost);
}

/// RED on 845b81b27: the sender hears nothing.
///
/// Kills: a living sender that counts as ended because another session has its old name, or because
/// its record cannot be read for a moment, and a result for the session that only has the name.
#[test]
fn a_renamed_sender_hears_of_its_lost_message() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoormove");
    let (far, moved) = ("cdoorold", "cdoornew");
    bench.start(far);
    let (asked, message) = afar(&bench, far, "WAITS: this one is dropped");
    public(&bench, &["rename", far, moved]);
    bench.start(far);
    let meta = bench.rig.dir(moved).join("meta");
    let good = fs::read(&meta).unwrap_or_default();
    let bad = [good.as_slice(), b"\xff"].concat();
    assert!(fs::write(&meta, bad).is_ok(), "SETUP: no text any more");
    bench.say("drop");
    let mut watch = Watch::start(&bench);
    watch.cycles(2);
    assert!(fs::write(&meta, good).is_ok(), "SETUP: the record is back");
    watch.cycles(3);
    bench.ended(moved, &message, "not delivered");
    let (open, shown) = bench.request(moved, &asked);
    assert!(!open && shown.contains("not delivered"), "{shown}");
    closed(&bench, &asked);
    let other = [bench.endings(far, ""), bench.endings(bench.session, "")].concat();
    assert!(other.is_empty(), "only for the sender: {other:?}");
}

/// RED on 845b81b27: the sender hears nothing.
///
/// `ae rename` moves the folder first and makes the link at the old name last. The watchdog under the
/// new name starts in between.
///
/// Kills: a sender in the own session that counts as ended during its rename.
#[test]
fn a_rename_of_the_own_session_loses_no_result() {
    if skip() {
        return;
    }
    let mut bench = Bench::new("cdoorself");
    let moved = "cdoorlater";
    let (sender, message) = bench.begin("ask", "WAITS: this one is dropped", "held");
    let asked = Said::of(sender.wait_with_output()).id();
    bench.say("drop");
    let old = bench.rig.dir(bench.session);
    public(&bench, &["rename", bench.session, moved]);
    assert!(fs::remove_file(&old).is_ok(), "SETUP: no link yet");
    bench.session = moved;
    let mut watch = Watch::start(&bench);
    watch.cycles(3);
    bench.ended(moved, &message, "not delivered");
    let linked = symlink(bench.rig.dir(moved), &old);
    assert!(linked.is_ok(), "SETUP: the rename is complete");
    watch.cycles(2);
    bench.ended(moved, &message, "not delivered");
    let (open, shown) = bench.request(moved, &asked);
    assert!(!open && shown.contains("not delivered"), "{shown}");
    closed(&bench, &asked);
}

/// The file of the one conversation of the worker.
#[track_caller]
fn transcript(bench: &Bench) -> PathBuf {
    let folders = list(&bench.home.join("projects"));
    let mut files: Vec<_> = folders.iter().flat_map(|folder| list(folder)).collect();
    assert_eq!(files.len(), 1, "SETUP: one conversation: {files:?}");
    files.remove(0)
}

/// Red if `resolve` in `deliver/direct/claude.rs` asks for `== launch`: the watchdog then reports the
/// end of a message that its client can still take.
#[test]
fn a_message_that_waits_in_a_live_client_has_no_end_yet() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorstill");
    bench.through("the working way");
    let queued = bench.abandon("WAITS: in the queue of the client", "held");
    bench.mark("hold", "");
    let untouched = bench.abandon("not claimed yet", "inbox");
    let mut watch = Watch::start(&bench);
    watch.cycles(3);
    assert_eq!(bench.endings(bench.session, ""), [""; 0], "both can arrive");
    bench.say("drop");
    bench.release(&untouched);
    watch.cycles(3);
    bench.ended(bench.session, &queued, "not delivered");
    let ends = bench.endings(bench.session, "");
    assert_eq!(ends.len(), 1, "a delivery needs no word: {ends:?}");
}

/// Red if `direct_row` in `board/claude.rs` asks for both marks (`&&` for `||`). Claude Code 2.1.358
/// wrote turns of a person with the source `queued`, and typed ones without an origin.
#[test]
fn one_mark_is_enough_for_the_turn_of_a_person() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoormarks");
    bench.through("the working way");
    let file = transcript(&bench);
    let good = fs::read_to_string(&file).unwrap_or_default();
    for (mark, other) in [
        ("\"origin\":{\"kind\":\"human\"},", ""),
        ("\"promptSource\":\"typed\"", "\"promptSource\":\"queued\""),
    ] {
        let next = good.replace(mark, other);
        assert_ne!(next, good, "SETUP: the turn had {mark}");
        assert!(fs::write(&file, next).is_ok(), "SETUP: without {mark}");
        bench.relaunch();
        bench.through(mark);
    }
}

/// Red if `proof` in `board/claude.rs` stops after its first window (`drain` for `!drain`), or finds
/// no turn in a window that starts inside a record (`<` for `>`).
#[test]
fn a_long_record_hides_no_delivery_and_no_turn() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorlong");
    bench.through("the working way");
    bench.abandon("WAITS: behind a long record", "held");
    let file = transcript(&bench);
    let rows = fs::read_to_string(&file).unwrap_or_default();
    let long = format!(
        "{rows}{{\"type\":\"progress\",\"text\":\"{}\"}}\n",
        "x".repeat(9 << 20)
    );
    assert!(fs::write(&file, long).is_ok(), "SETUP: a long record");
    bench.say("enter");
    bench.relaunch();
    assert_eq!(bench.endings(bench.session, ""), [""; 0], "it arrived");
    let stop = bench.run("interrupt", &[PEER, "stop that"], "lead");
    assert_eq!(stop.code, Some(0), "SETUP: a typed turn: {stop:?}");
    bench.through("behind the long record");
}
