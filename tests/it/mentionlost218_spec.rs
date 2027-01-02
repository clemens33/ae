//! FROZEN ACCEPTANCE (slice mentionlost218): a lost message that only mentions a request does not
//! close it.
//!
//! ORACLE: the invariant of the slice. Only the loss of the message that OPENED a request closes this
//! request as not delivered. A plain `send` with "[ae-...]" or "[review-...]" in its text takes that id
//! as its reference. When it is lost, the request stays open, its sender hears of the loss one time as
//! of any other message, and the notice does not say that the request is closed. A row of an earlier
//! version closes nothing on doubt.
//!
//! That the loss of an `ask` or a `review` itself closes it is pinned in `lostmail210_spec.rs`; one
//! lost `ask` stands here as the control. The Codex half is `mentionlost218_codex_spec.rs`.

use super::*;

/// What a row in the journal about a queued message held in 2027.1.12.
const OLD_ROW: [&str; 16] = [
    "ts",
    "actor",
    "action",
    "target",
    "ref",
    "actor_slot",
    "actor_session",
    "target_slot",
    "target_session",
    "actor_session_id",
    "target_session_id",
    "summary",
    "target_launch_id",
    "outcome",
    "reason",
    "schema_version",
];

/// The sender hears that its message was lost, and nothing about a closed request.
#[track_caller]
fn only_the_message(notice: &str) {
    assert!(
        says_send_again(notice) && !notice.contains("ask again") && !notice.contains("closed"),
        "the request is open: {notice}"
    );
}

impl Bench {
    /// The request `id` of the lead of `session` still waits for its answer.
    #[track_caller]
    fn waits(&self, session: &str, id: &str) {
        let (open, shown) = self.request(session, id);
        assert!(open && !shown.contains("not delivered"), "{id}: {shown}");
    }

    /// The worker owes an answer to `id`.
    fn owes(&self, id: &str) -> bool {
        let inbox = self.run("requests", &["inbox"], PEER).text();
        let pending = |line: &str| line.starts_with("pending") && line.contains(id);
        inbox.lines().any(pending)
    }
}

/// Two requests arrive, and the worker works on them. The lead sends a note about each of them, and a
/// second worker sends a hint about the first one. An interrupt removes all three, and a new request.
///
/// Kills: a request that closes because a note about it was lost, whoever wrote the note, a notice that
/// calls the request closed, no notice at all, and a repair after which a lost request stays open.
#[test]
fn mentionlost218_a_lost_note_about_a_request_leaves_it_open() {
    if skip() {
        return;
    }
    let bench = Bench::new("mention");
    bench.through("the working way");
    let spawn = helper(&bench.rig.dir(bench.session).join("spawn"));
    let words = ["kid", "--using", "leadp", "--", "its task"];
    let kid = Said::of(bench.outside(spawn, &words).output());
    assert_eq!(kid.code, Some(0), "SETUP: a second worker: {kid:?}");
    let asked = bench.run("ask", &[PEER, "the question"], "lead").id();
    let review = bench.run("review", &[PEER, "the diff"], "lead").id();
    bench.busy();
    let note = format!("[{asked}] WAITS: alpha note");
    bench.send(&note).outcome("queued");
    let note = format!("one more point for [{review}] WAITS: beta note");
    bench.send(&note).outcome("queued");
    let hint = format!("see [{asked}] WAITS: gamma hint");
    bench.run("send", &[PEER, &hint], "kid").outcome("queued");
    let lost = bench.run("ask", &[PEER, "WAITS: delta question"], "lead");
    let lost = lost.id();
    for id in [&asked, &review, &lost] {
        assert!(bench.owes(id), "SETUP: {id} is open");
    }
    bench.say("drop");
    let mut watch = Watch::start(&bench);
    for words in ["alpha note", "beta note"] {
        let notice = bench.told_once(&mut [&mut watch], bench.session, LEAD, words);
        only_the_message(&notice);
    }
    let panes = bench.rig.panes(bench.session);
    let slot = panes.into_iter().find(|(_, _, name)| name == "kid");
    let (_, slot, _) = slot.unwrap_or_else(|| panic!("SETUP: a slot of the second worker"));
    only_the_message(&bench.told_once(&mut [&mut watch], bench.session, &slot, "gamma hint"));
    for id in [&asked, &review] {
        bench.waits(bench.session, id);
        assert!(bench.owes(id), "the worker still works on {id}");
    }
    let notice = bench.told_once(&mut [&mut watch], bench.session, LEAD, "delta question");
    assert!(notice.contains("closed"), "nobody has it: {notice}");
    let (open, shown) = bench.request(bench.session, &lost);
    assert!(!open && shown.contains("not delivered"), "{shown}");
}

/// The journal of each of the two sessions has its own copy of the request.
///
/// Kills: a repair of the journal of the sender alone, or of the worker alone.
#[test]
fn mentionlost218_both_copies_of_a_request_between_two_sessions_stay_open() {
    if skip() {
        return;
    }
    let mut bench = Bench::new("mentionhome");
    let far = "mentionfar";
    bench.through("the working way");
    bench.start(far);
    let to = format!("@{}:{PEER}", bench.session);
    let words = ["--cross-session", &to, "the far question"];
    let asked = Said::of(bench.helper_in(far, "ask", &words, "lead").output()).id();
    bench.busy();
    let note = format!("[{asked}] WAITS: epsilon note");
    let words = ["--cross-session", &to, &note];
    Said::of(bench.helper_in(far, "send", &words, "lead").output()).outcome("queued");
    assert!(bench.owes(&asked), "SETUP: it is open here");
    bench.say("drop");
    let (mut own, mut other) = (Watch::start(&bench), bench.watch_of(far));
    let notice = bench.told_once(&mut [&mut own, &mut other], far, LEAD, "epsilon note");
    only_the_message(&notice);
    bench.waits(far, &asked);
    assert!(bench.owes(&asked), "the worker still works on it");
}

/// ae was upgraded while the note waited, so the row about it has no field that 2027.1.12 did not
/// write. What a lost request with such a row does is not pinned here.
///
/// Kills: a repair that takes a row without its new field for the message that opened the request.
#[test]
fn mentionlost218_a_row_of_an_earlier_version_closes_nothing_on_doubt() {
    if skip() {
        return;
    }
    let bench = Bench::new("mentionold");
    bench.through("the working way");
    let asked = bench.run("ask", &[PEER, "the question"], "lead").id();
    bench.busy();
    let note = format!("[{asked}] WAITS: zulu note");
    bench.send(&note).outcome("queued");
    let file = bench.rig.dir(bench.session).join("events.jsonl");
    let journal = fs::read_to_string(&file).unwrap_or_default();
    let mut count = 0;
    let mut older = String::new();
    for line in journal.lines() {
        let row = parse(line).unwrap_or_else(|why| panic!("SETUP: {why:?} {line}"));
        let own = row.get_str("action") == Some("direct-pending");
        if own && row.get_str("ref") == Some(asked.as_str()) {
            count += 1;
            let kept = OLD_ROW
                .iter()
                .filter_map(|key| Some((*key, row.get(key)?.clone())));
            older.push_str(&Value::obj(kept).render());
        } else {
            older.push_str(line);
        }
        older.push('\n');
    }
    assert_eq!(count, 2, "SETUP: the question and the note: {journal}");
    assert!(fs::write(&file, older).is_ok(), "SETUP: the older rows");
    bench.say("drop");
    let mut watch = Watch::start(&bench);
    only_the_message(&bench.told_once(&mut [&mut watch], bench.session, LEAD, "zulu note"));
    bench.waits(bench.session, &asked);
    assert!(bench.owes(&asked), "the worker still works on it");
}
