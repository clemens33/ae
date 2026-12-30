//! Acceptance of what a seat reads about its own requests when earlier seats held its slot (slice
//! `inboxseat`): `requests mine`, `requests inbox`, the memory pack and the question before a
//! compaction. The last `retire` record of the slot ends the seats before the reader. Their closed
//! requests are only counted. Their open requests stay, with the recorded names, and say so.
//!
//! The expected values come from the contract, never from a run. Each red test names the line of
//! the base `e8612405a` that makes it fail. Each other test pins what must not change.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixture setup reads scratch state and fails on setup errors"
)]

use std::fmt::Write as _;
use std::fs;
use std::ops::RangeInclusive;
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::renametell_routing_spec::{A, B, CEILING, Rig};

/// The lowest free slot of a spawned worker. ae gives it to the next worker again.
const SLOT: &str = "spawned.0";

/// One of the two tables that a seat reads about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Table {
    mode: &'static str,
    /// The first digit of the last part of its ids.
    digit: char,
    /// What stands before the text of a request of an earlier seat.
    words: &'static str,
}

const INBOX: Table = Table {
    mode: "inbox",
    digit: '1',
    words: "[sent to an earlier seat of this slot]",
};
const MINE: Table = Table {
    mode: "mine",
    digit: '2',
    words: "[sent by an earlier seat of this slot]",
};

impl Table {
    /// Request `n` of `seat` in this table. The id has the grammar of a real one. Its last part
    /// says the table, the seat (`a`, `b` or `c`) and the number.
    fn id(self, seat: char, n: u32) -> String {
        format!("ae-20261230T000000Z-{}{seat}{n:06}", self.digit)
    }

    /// The ids of these numbers of these seats, in this order.
    fn ids(self, rows: &[(char, RangeInclusive<u32>)]) -> Vec<String> {
        let mut ids = Vec::new();
        for (seat, numbers) in rows {
            ids.extend(numbers.clone().map(|n| self.id(*seat, n)));
        }
        ids
    }
}

/// One end of a request, as a record names it.
#[derive(Clone, Copy)]
struct End {
    name: &'static str,
    slot: &'static str,
    session: &'static str,
    id: &'static str,
}

/// An agent of the session `s`.
const fn local(name: &'static str, slot: &'static str) -> End {
    End {
        name,
        slot,
        session: "s",
        id: A,
    }
}

const LEAD: End = local("lead", "main");
/// The lead of another session.
const REMOTE: End = End {
    name: "@req:lead",
    slot: "main",
    session: "req",
    id: B,
};

/// A journal written by hand. Each record is one minute OLDER than the one before it. So a reader
/// that goes by time instead of by place takes the wrong seat.
struct Journal {
    text: String,
    stamp: i64,
}

impl Journal {
    fn new() -> Self {
        Self {
            text: String::new(),
            stamp: ae::time::Timestamp::now().epoch(),
        }
    }

    /// One record. `rest` holds its members after the stamp and the action.
    fn record(&mut self, action: &str, rest: &str) {
        let ts = ae::time::Timestamp::from_epoch(self.stamp);
        self.stamp -= 60;
        let _ = writeln!(self.text, r#"{{"ts":"{ts}","action":"{action}",{rest}}}"#);
    }

    /// A record about request `id`.
    fn about(&mut self, action: &str, id: &str, from: End, to: End, text: &str) {
        let rest = format!(
            r#""actor":"{}","target":"{}","ref":"{id}","actor_slot":"{}","actor_session":"{}","target_slot":"{}","target_session":"{}","actor_session_id":"{}","target_session_id":"{}","summary":"{text}""#,
            from.name, to.name, from.slot, from.session, to.slot, to.session, from.id, to.id
        );
        self.record(action, &rest);
    }

    /// Request `n` of `seat` in `table`, between `holder` of the slot and `peer`.
    fn asked(&mut self, table: Table, (seat, n): (char, u32), holder: End, peer: End) {
        let (from, to) = if table == INBOX {
            (peer, holder)
        } else {
            (holder, peer)
        };
        let text = format!("question {seat}{n}");
        self.about("ask", &table.id(seat, n), from, to, &text);
    }

    /// The same request with its answer.
    fn answered(&mut self, table: Table, (seat, n): (char, u32), holder: End, peer: End) {
        self.asked(table, (seat, n), holder, peer);
        let (from, to) = if table == INBOX {
            (holder, peer)
        } else {
            (peer, holder)
        };
        self.about("reply", &table.id(seat, n), from, to, &answer(seat, n));
    }

    /// The end of the seat in [`SLOT`], as `ae retire` records it: by its slot alone. `more` adds
    /// members.
    fn retired(&mut self, more: &str) {
        let rest = format!(
            r#""actor":"lead","target":"gone","target_slot":"{SLOT}"{more},"summary":"tool=claude""#
        );
        self.record("retire", &rest);
    }

    /// The next worker starts. A real record names no slot.
    fn spawned(&mut self, name: &str) {
        let rest = format!(r#""actor":"lead","target":"{name}","summary":"work""#);
        self.record("spawn", &rest);
    }
}

/// The text of a reply. The first one to seat `b` is longer than a row shows.
fn answer(seat: char, n: u32) -> String {
    if (seat, n) == ('b', 1) {
        "x".repeat(200)
    } else {
        format!("answer {seat}{n}")
    }
}

/// Three seats held the slot, one after the other. The first and the third have the same name.
/// Both tables hold for the first, `a`: 1 answered, 2 open, 3 open for ever. For the second, `b`:
/// 1 to 9 answered. For the third, `c`, who reads: 2 answered ones to it and 12 from it, then one
/// open. `retires` says whether the journal has the two records that end a seat.
fn three_seats(retires: bool) -> String {
    let (worker, helper) = (local("worker", SLOT), local("helper", SLOT));
    let mut journal = Journal::new();
    for table in [INBOX, MINE] {
        journal.answered(table, ('a', 1), worker, LEAD);
        journal.asked(table, ('a', 2), worker, LEAD);
    }
    // No `retire` closes these two. ae cannot parse the stamp of the one. The other asks a seat of
    // another session, which accepted it.
    let _ = writeln!(
        journal.text,
        r#"{{"ts":"t1","action":"ask","actor":"lead","target":"worker","ref":"{}","actor_slot":"main","actor_session":"s","target_slot":"{SLOT}","target_session":"s","summary":"question a3"}}"#,
        INBOX.id('a', 3)
    );
    journal.asked(MINE, ('a', 3), worker, REMOTE);
    journal.about("accept", &MINE.id('a', 3), REMOTE, worker, "I look at it");
    if retires {
        journal.retired("");
    }
    journal.spawned("helper");
    for table in [INBOX, MINE] {
        for n in 1..=9 {
            journal.answered(table, ('b', n), helper, LEAD);
        }
    }
    if retires {
        // A record that names its session counts when it names this one.
        journal.retired(&format!(
            r#","target_session":"s","target_session_id":"{A}""#
        ));
    }
    journal.spawned("worker");
    for (table, closed) in [(INBOX, 2), (MINE, 12)] {
        for n in 1..=closed {
            journal.answered(table, ('c', n), worker, LEAD);
        }
        journal.asked(table, ('c', closed + 1), worker, LEAD);
    }
    journal.text
}

/// A session `s` with this journal, whose seat `worker` holds the slot. Returns the pane of that
/// seat.
fn world(tag: &str, journal: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    rig.create("s", A);
    let pane = seat(&rig, "s", "worker", "tok-now");
    writes(&rig, journal);
    (rig, pane)
}

/// The session `s` has this journal.
fn writes(rig: &Rig, journal: &str) {
    fs::write(rig.dir("s").join("events.jsonl"), journal).expect("the journal");
}

/// A spawned seat of `session` in [`SLOT`]: the fake composer in its own window, the stamps of its
/// pane and its roster rows. Returns the pane.
fn seat(rig: &Rig, session: &str, agent: &str, launch: &str) -> String {
    let (target, run) = (format!("{session}:"), composer(rig, launch));
    let made = [
        "new-window",
        "-dP",
        "-F",
        "#{pane_id}",
        "-t",
        &target,
        "-n",
        agent,
        &run,
    ];
    let pane = rig.tmux(&made).trim().to_owned();
    for (stamp, value) in [("@ae_slot", SLOT), ("@ae_agent", agent)] {
        rig.tmux(&["set-option", "-p", "-t", &pane, stamp, value]);
    }
    let meta = rig.dir(session).join("meta");
    let rows = format!(
        "{}seat.{SLOT}={agent}\nprofile.{SLOT}=fake\nagent_bin.{SLOT}=claude\nharness_session.{SLOT}=pending\nlaunch_id.{SLOT}={launch}\npane.{SLOT}={pane}\n",
        fs::read_to_string(&meta).expect("the session meta")
    );
    fs::write(&meta, rows).expect("the rows of the seat");
    drawn(rig, &pane);
    pane
}

/// The command of the fake composer of the start `launch`.
fn composer(rig: &Rig, launch: &str) -> String {
    let agent = rig.scratch.join("claude");
    let receipt = rig.receipt("spawned", launch);
    format!("exec perl {} {}", agent.display(), receipt.display())
}

/// Wait until the fake composer in `pane` has drawn its frame.
fn drawn(rig: &Rig, pane: &str) {
    let deadline = Instant::now() + CEILING;
    while !rig
        .tmux(&["capture-pane", "-p", "-t", pane])
        .contains("fake-model")
    {
        assert!(Instant::now() < deadline, "SETUP: no fake composer");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A real question of the agent in `pane` to the lead of the session `resp`. Returns its id.
fn asks_abroad(rig: &Rig, pane: &str) -> String {
    let words = ["--cross-session", "@resp:lead", "question"];
    let (code, out, err) = rig.helper("req", "ask", &words, Some(pane));
    assert_eq!(code, Some(0), "SETUP: ask: {out}{err}");
    out.trim().to_owned()
}

/// A printed table.
#[derive(Debug)]
struct View {
    /// Each row: its status, its id, the sender, the target and the text.
    rows: Vec<[String; 5]>,
    /// The lines after the header that are no rows.
    rest: Vec<String>,
}

impl View {
    fn ids(&self) -> Vec<&str> {
        self.rows.iter().map(|row| row[1].as_str()).collect()
    }

    /// The ids of the rows that say that they are of an earlier seat.
    fn marked(&self) -> Vec<&str> {
        let is_marked = |row: &&[String; 5]| row[4].contains("an earlier seat of this slot");
        let marked = self.rows.iter().filter(is_marked);
        marked.map(|row| row[1].as_str()).collect()
    }

    /// No word about an earlier seat, and no footer.
    fn is_plain(&self) -> bool {
        self.marked().is_empty() && self.rest.is_empty()
    }
}

/// The cells of one line, or `None` when it is no row. No cell here holds a space, except the text.
fn row(line: &str) -> Option<[String; 5]> {
    let mut rest = line;
    let [status, _, id, _, from, to]: [String; 6] = std::array::from_fn(|_| {
        let (cell, tail) = rest.trim_start().split_once(' ').unwrap_or_default();
        rest = tail;
        cell.to_owned()
    });
    ["pending", "accepted", "replied", "cancelled", "retired"]
        .contains(&status.as_str())
        .then(|| [status, id, from, to, rest.trim_start().to_owned()])
}

/// What `ae @<session> requests <mode> <tail>` prints for the agent in `pane`.
fn view(rig: &Rig, session: &str, table: Table, tail: &str, pane: &str) -> View {
    let mut words = vec![table.mode];
    words.extend(tail.split_whitespace());
    let (code, out, err) = rig.helper(session, "requests", &words, Some(pane));
    assert_eq!(code, Some(0), "{words:?}: {out}{err}");
    assert!(out.starts_with("STATUS"), "{words:?}: {out}{err}");
    let mut seen = View {
        rows: Vec::new(),
        rest: Vec::new(),
    };
    for line in out.lines().skip(1) {
        match row(line) {
            Some(cells) => seen.rows.push(cells),
            None => seen.rest.push(line.to_owned()),
        }
    }
    seen
}

/// The last line of a table that leaves out `own` closed rows of the seat that reads, and
/// `earlier` ones of the seats before it.
fn footer(rig: &Rig, session: &str, table: Table, own: usize, earlier: usize) -> String {
    let clause = if earlier == 0 {
        String::new()
    } else {
        format!(", and {earlier} of earlier seats in this slot")
    };
    format!(
        "{own} older closed requests hidden{clause}; all of them: '{}' {} --limit 0",
        rig.dir(session).join("requests").display(),
        table.mode
    )
}

/// The first question of a real `ae compact` of the session `s`. It goes to the main seat. The run
/// then waits for the answer, and the return of this function ends it.
fn first_checkpoint(rig: &Rig) -> String {
    let mut command = rig.command(None);
    let mut run = command
        .env("AE_NO_AUTOSTART", "1")
        .args(["compact", "s"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ae compact");
    let asked = || {
        fs::read_to_string(rig.dir("s").join("events.jsonl"))
            .expect("the journal")
            .lines()
            .filter_map(|line| ae::events::Event::parse_line(line).ok())
            .find(|event| event.action == "ask" && event.actor.starts_with("ae:seats:"))
            .and_then(|event| event.body_file)
    };
    let deadline = Instant::now() + CEILING;
    loop {
        if let Some(path) = asked() {
            return fs::read_to_string(path).expect("the text of the question");
        }
        let has_ended = !matches!(run.try_wait(), Ok(None));
        if has_ended || Instant::now() > deadline {
            let said = super::cli::bounded(run, Duration::ZERO);
            panic!("SETUP: ae compact asked nothing: {said:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The default table and `--limit 1`: the own closed rows up to the limit, every open row, and one
/// footer that counts the own hidden rows apart from those of the seats before.
///
/// RED on the base: `requests.rs:620` takes every row of the slot, so the inbox shows `b2` to `b9`.
/// `requests.rs:626` counts them for the limit, and `requests.rs:637` writes the old footer. In
/// `mine` the ids are right on the base, but `requests.rs:635` prints no words before `a3`.
///
/// Kills: a cut by name, by time or after the limit, a count of all hidden rows in one number, an
/// open row that is lost, and a closed row that is only marked.
#[test]
fn a_seat_reads_its_own_requests_and_every_open_one_of_its_slot() {
    let (rig, pane) = world("is-default", &three_seats(true));
    for (table, tail, rows, hidden) in [
        (INBOX, "", [('a', 3..=3), ('c', 1..=3)], 0),
        (INBOX, "--limit 1", [('a', 3..=3), ('c', 2..=3)], 1),
        (MINE, "", [('a', 3..=3), ('c', 3..=13)], 2),
        (MINE, "--limit 1", [('a', 3..=3), ('c', 12..=13)], 11),
    ] {
        let seen = view(&rig, "s", table, tail, &pane);
        assert_eq!(seen.ids(), table.ids(&rows), "{tail} {seen:?}");
        assert_eq!(seen.marked(), [table.id('a', 3)], "{tail} {seen:?}");
        let last = footer(&rig, "s", table, hidden, 11);
        assert_eq!(seen.rest, [last], "{tail} {seen:?}");
    }
    // The open rows keep the recorded names and their status word.
    for (table, status, from, to) in [
        (INBOX, "pending", "lead", "worker"),
        (MINE, "accepted", "worker", "@req:lead"),
    ] {
        let seen = view(&rig, "s", table, "", &pane);
        let text = format!("{} question a3", table.words);
        let want = [status, &table.id('a', 3), from, to, &text].map(str::to_owned);
        assert_eq!(seen.rows[0], want, "{seen:?}");
    }
}

/// `--limit 0` loses nothing: every row in its place, with its own status and text. The words stand
/// before the text of each row of the seats before, closed or open, and on no other row.
///
/// RED on the base: `requests.rs:635` prints each row without the words.
///
/// Kills: a cut that also holds for `--limit 0`, words on open rows only, words that take room from
/// the 160 characters of a text, and a footer.
#[test]
fn limit_zero_reads_every_request_and_says_which_are_of_earlier_seats() {
    let (rig, pane) = world("is-all", &three_seats(true));
    for (table, open, closed) in [(INBOX, "pending", 2), (MINE, "accepted", 12)] {
        let mut rows = vec![
            ('a', 1, "replied", answer('a', 1)),
            ('a', 2, "retired", "question a2".to_owned()),
            ('a', 3, open, "question a3".to_owned()),
            ('b', 1, "replied", format!("{}…", "x".repeat(159))),
        ];
        rows.extend((2..=9).map(|n| ('b', n, "replied", answer('b', n))));
        rows.extend((1..=closed).map(|n| ('c', n, "replied", answer('c', n))));
        let last = closed + 1;
        rows.push(('c', last, "pending", format!("question c{last}")));
        let want: Vec<[String; 3]> = rows
            .into_iter()
            .map(|(seat, n, status, text)| {
                let text = if seat == 'c' {
                    text
                } else {
                    format!("{} {text}", table.words)
                };
                [status.to_owned(), table.id(seat, n), text]
            })
            .collect();
        let seen = view(&rig, "s", table, "--limit 0", &pane);
        // No footer of hidden rows. The table cuts the text of `b1`, so it names `--show`.
        let way = super::reqtext_spec::way(&rig.dir("s"));
        assert_eq!(seen.rest, [way], "{seen:?}");
        let got: Vec<[String; 3]> = seen
            .rows
            .into_iter()
            .map(|[status, id, _, _, text]| [status, id, text])
            .collect();
        assert_eq!(got, want);
    }
}

/// Real records. A worker asks an agent of another session, retires, and the next worker gets its
/// slot. The open question stays in sight under the old name, and the new worker can close it. An
/// open row alone brings no footer. The count of the session and `requests all` stay as they are.
///
/// RED on the base: `requests.rs:635` prints the question of the old worker without the words.
///
/// Kills: an open row that vanishes, or that reads like a question of the new worker, and words in
/// the table of the whole session.
#[test]
fn an_open_question_of_a_retired_seat_stays_until_the_next_seat_withdraws_it() {
    let rig = Rig::new("is-real");
    let [lead, _] = rig.create("req", A);
    rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let first = asks_abroad(&rig, &old);
    let retired = rig.helper("req", "retire", &["worker"], Some(&lead));
    assert_eq!(retired.0, Some(0), "SETUP: retire: {retired:?}");
    let new = seat(&rig, "req", "helper", "tok-new");
    let second = asks_abroad(&rig, &new);

    let seen = view(&rig, "req", MINE, "", &new);
    let marked = format!("{} question", MINE.words);
    let want = [
        ["pending", &first, "worker", "@resp:lead", &marked],
        ["pending", &second, "helper", "@resp:lead", "question"],
    ];
    assert_eq!(seen.rows, want.map(|row| row.map(str::to_owned)));
    assert!(seen.rest.is_empty(), "no closed row is hidden: {seen:?}");

    let all = rig.helper("req", "requests", &["all"], Some(&new));
    let keeps_words = all.1.contains(&first) && !all.1.contains("earlier seat");
    assert!(keeps_words, "{all:?}");
    let waits = || {
        let read = ae::session::SessionRead::open(&rig.dir("req"));
        read.expect("the journal").pending.len()
    };
    assert_eq!(waits(), 2, "the session still waits for both");

    let words = [first.as_str(), "nobody needs it now"];
    let closed = rig.helper("req", "withdraw", &words, Some(&new));
    assert_eq!(closed.0, Some(0), "{closed:?}");
    assert_eq!(waits(), 1, "the session waits for the other one");
    let seen = view(&rig, "req", MINE, "", &new);
    assert_eq!(seen.ids(), [second.as_str()], "{seen:?}");
    let last = footer(&rig, "req", MINE, 0, 1);
    assert_eq!(seen.rest, [last], "{seen:?}");
}

/// Section 5 of the memory pack (`ae brief s --seat worker`): the closed rows of the seats before
/// are left out. Their open rows stay with their text and carry the words at the end of the first
/// line.
///
/// RED on the base: `seatpack.rs:868` takes every closed row of the slot, and `seatpack.rs:1305`
/// writes no words.
///
/// Kills: a pack that tells a new seat what others did, an open row that is lost, and words on a
/// row of the seat itself.
#[test]
fn the_memory_pack_leaves_out_what_was_closed_for_an_earlier_seat() {
    let (rig, _) = world("is-pack", &three_seats(true));
    let (code, out, err) = rig.run(&["brief", "s", "--seat", "worker"], None);
    assert_eq!(code, Some(0), "{err}");
    let (_, section) = out.split_once("## 5. requests\n").expect("section 5");
    let (section, _) = section.split_once("## 6. ").expect("section 6");
    let (open, closed) = section
        .split_once("closed in the last 24 h:\n")
        .expect("the closed rows");
    let ids = |rows: &str| {
        let mut ids: Vec<String> = rows
            .lines()
            .filter_map(|line| line.strip_prefix("  ae-")?.split_once("  "))
            .map(|(id, _)| format!("ae-{id}"))
            .collect();
        ids.sort();
        ids
    };
    let mut want = INBOX.ids(&[('c', 1..=2)]);
    want.extend(MINE.ids(&[('c', 1..=12)]));
    assert_eq!(ids(closed), want, "closed: {section}");
    let mut want = INBOX.ids(&[('a', 3..=3), ('c', 3..=3)]);
    want.extend(MINE.ids(&[('a', 3..=3), ('c', 13..=13)]));
    assert_eq!(ids(open), want, "open: {section}");
    for (table, peer) in [(INBOX, "from lead"), (MINE, "to @req:lead")] {
        let head = format!("  {}  ask  {peer}  ", table.id('a', 3));
        let mut lines = open.lines().skip_while(|line| !line.starts_with(&head));
        let first = lines.next().expect("the open row");
        let words = format!("  {}", table.words);
        assert!(first.ends_with(&words), "{first}: {section}");
        assert_eq!(lines.next(), Some("    question a3"), "{section}");
    }
    let marks = section.matches("an earlier seat of this slot").count();
    assert_eq!(marks, 2, "only the two open rows: {section}");
}

/// These records end no seat of this slot, or they stand before its first row. In each journal a
/// `retire` of the slot stands before every row, so a cut exists, and it hides nothing after it.
///
/// Guard, green on the base.
///
/// Kills: a cut at the first record that looks like the end of a seat: of the peer, without a slot,
/// that ae cannot parse, of another session by its name or by its id, or of one request. Also a
/// request that is judged by its first opening instead of its newest one.
#[test]
fn a_record_that_ends_no_seat_of_this_slot_hides_nothing() {
    let (rig, pane) = world("is-nocut", "");
    let (worker, scribe) = (local("worker", SLOT), local("scribe", "spawned.1"));
    let own = format!(r#""target":"gone","target_slot":"{SLOT}""#);
    let good = "2026-12-30T00:00:00Z";
    let dropped = INBOX.id('a', 2);
    for (what, ts, action, rest) in [
        ("no slot", good, "retire", r#""target":"worker""#.to_owned()),
        ("a bad stamp", "t1", "retire", own.clone()),
        (
            "another name",
            good,
            "retire",
            format!(r#"{own},"target_session":"req""#),
        ),
        (
            "another id",
            good,
            "retire",
            format!(r#"{own},"target_session":"s","target_session_id":"{B}""#),
        ),
        (
            "one request",
            good,
            "retire-request",
            format!(
                r#"{own},"ref":"{dropped}","target_session":"s","target_session_id":"{A}","summary":"dropped""#
            ),
        ),
        (
            "the peer",
            good,
            "retire",
            r#""target":"gone","target_slot":"spawned.1""#.to_owned(),
        ),
    ] {
        let mut journal = Journal::new();
        // The seat before had `a1` too, under the same id. Its newest opening is of this seat.
        for table in [INBOX, MINE] {
            journal.asked(table, ('a', 1), worker, scribe);
        }
        journal.retired("");
        for table in [INBOX, MINE] {
            journal.answered(table, ('a', 1), worker, scribe);
            journal.asked(table, ('a', 2), worker, scribe);
        }
        let _ = writeln!(
            journal.text,
            r#"{{"ts":"{ts}","actor":"lead","action":"{action}",{rest}}}"#
        );
        for table in [INBOX, MINE] {
            journal.answered(table, ('c', 1), worker, scribe);
        }
        writes(&rig, &journal.text);
        for table in [INBOX, MINE] {
            let seen = view(&rig, "s", table, "", &pane);
            let want = table.ids(&[('a', 1..=2), ('c', 1..=1)]);
            assert_eq!(seen.ids(), want, "{what}: {seen:?}");
            assert!(seen.is_plain(), "{what}: {seen:?}");
        }
    }
    // In the last journal the peer retired. Its asker still reads who owed the answer.
    let seen = view(&rig, "s", MINE, "", &pane);
    let [status, _, from, to, _] = &seen.rows[1];
    assert_eq!([status, from, to], ["retired", "worker", "scribe"]);
}

/// A pane of the session `req` reads the journal of `s`. It holds the same slot number, and that
/// slot of `s` was used again. The record there ends a seat of `s`, not this one.
///
/// Guard, green on the base.
///
/// Kills: a cut that compares the slot and forgets the session.
#[test]
fn a_reader_of_another_session_keeps_the_rows_of_its_own_slot() {
    let (rig, _) = world("is-remote", "");
    rig.create("req", B);
    let pane = seat(&rig, "req", "guest", "tok-guest");
    let guest = End {
        name: "@req:guest",
        slot: SLOT,
        ..REMOTE
    };
    let mut journal = Journal::new();
    for table in [INBOX, MINE] {
        journal.answered(table, ('a', 1), guest, LEAD);
        journal.asked(table, ('a', 2), guest, LEAD);
    }
    journal.retired("");
    writes(&rig, &journal.text);
    for table in [INBOX, MINE] {
        let seen = view(&rig, "s", table, "", &pane);
        assert_eq!(seen.ids(), table.ids(&[('a', 1..=2)]), "{seen:?}");
        assert!(seen.is_plain(), "{seen:?}");
    }
}

/// The three seats once more, but both `retire` records are gone, as after a trim of the journal.
/// Then ae cannot tell the seats apart, so it shows instead of hides.
///
/// Guard, green on the base.
///
/// Kills: a cut at a `spawn` record, by a gap in time or by a new name, and a clause that counts
/// what ae cannot know.
#[test]
fn without_the_record_of_a_retire_the_tables_stay_as_they_are() {
    let (rig, pane) = world("is-trim", &three_seats(false));
    let inbox = vec![('a', 2..=3), ('b', 2..=9), ('c', 1..=3)];
    let mine = vec![('a', 2..=3), ('c', 3..=13)];
    for (table, rows, hidden) in [(INBOX, inbox, 2), (MINE, mine, 12)] {
        let seen = view(&rig, "s", table, "", &pane);
        assert_eq!(seen.ids(), table.ids(&rows), "{seen:?}");
        assert!(seen.marked().is_empty(), "{seen:?}");
        let last = footer(&rig, "s", table, hidden, 0);
        assert_eq!(seen.rest, [last], "{seen:?}");
    }
}

/// The session gets a new name, then the seat gets one, then a reseat starts it again. It stays the
/// same seat, so it keeps every request, closed or open.
///
/// Guard, green on the base.
///
/// Kills: a cut by the name of the session or of the seat, by the launch id or by a `reseat` record.
#[test]
fn a_new_name_and_a_new_start_keep_every_request_of_a_seat() {
    let worker = local("worker", SLOT);
    let mut journal = Journal::new();
    for table in [INBOX, MINE] {
        journal.answered(table, ('c', 1), worker, LEAD);
        journal.asked(table, ('c', 2), worker, LEAD);
    }
    let (rig, pane) = world("is-keeps", &journal.text);
    let keeps = |after: &str| {
        for table in [INBOX, MINE] {
            let seen = view(&rig, "new", table, "", &pane);
            assert_eq!(seen.ids(), table.ids(&[('c', 1..=2)]), "{after}: {seen:?}");
            assert!(seen.is_plain(), "{after}: {seen:?}");
        }
    };
    let renamed = rig.run(&["rename", "s", "new"], None);
    assert_eq!(renamed.0, Some(0), "SETUP: rename: {renamed:?}");
    keeps("a new name of the session");

    let meta = rig.dir("new").join("meta");
    let becomes = |key: &str, old: &str, new: &str| {
        let text = fs::read_to_string(&meta).expect("the session meta");
        let row = format!("{key}.{SLOT}={old}\n");
        assert_eq!(text.matches(&row).count(), 1, "SETUP: {row}{text}");
        let text = text.replace(&row, &format!("{key}.{SLOT}={new}\n"));
        fs::write(&meta, text).expect("the session meta");
    };
    // No verb of ae renames a seat. Its stamp and its roster row are all that a new name changes.
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "helper"]);
    becomes("seat", "worker", "helper");
    keeps("a new name of the seat");

    // What a reseat leaves: the same pane with a new process, a new launch id and its own record.
    let run = composer(&rig, "tok-next");
    rig.tmux(&["respawn-pane", "-k", "-t", &pane, &run]);
    drawn(&rig, &pane);
    becomes("launch_id", "tok-now", "tok-next");
    let record = format!(
        r#"{{"ts":"2026-12-30T00:00:00Z","actor":"lead","action":"reseat","target":"helper","target_slot":"{SLOT}","summary":"stopped claude in place"}}"#
    );
    rig.append("new", &record);
    keeps("a reseat");
}

/// `ae compact` asks each seat to save its state and names its open requests. The main seat has five
/// rows without an answer. The `retire` of a worker closed two of them.
///
/// RED on the base: `seatcompact_run.rs:353` reads the rows without the session, so no `retire`
/// closes one, and the question names `a2` of both tables too.
///
/// Kills: a question that sends the seat after answers that nobody waits for, and one that names no
/// open request.
#[test]
fn the_question_before_a_compaction_names_no_request_that_a_retire_closed() {
    let (rig, _) = world("is-compact", &three_seats(true));
    let text = first_checkpoint(&rig);
    let title = "Open request ids involving this seat:\n";
    let (_, list) = text.split_once(title).expect("the list of open requests");
    let is_id = |line: &&str| line.starts_with("ae-");
    let mut named: Vec<&str> = list.lines().take_while(is_id).collect();
    named.sort_unstable();
    let mut want = INBOX.ids(&[('a', 3..=3), ('c', 3..=3)]);
    want.push(MINE.id('c', 13));
    assert_eq!(named, want, "{text}");
}

/// `requests all` is the table of the session, not of a seat. A reader in a used slot gets the same
/// rows as anyone else: one count of hidden rows, and no words about earlier seats.
///
/// Guard, green on the base.
///
/// Kills: a table of the session that leaves out, counts apart or marks the rows of earlier seats.
#[test]
fn the_table_of_the_whole_session_knows_no_earlier_seats() {
    let (rig, pane) = world("is-session", &three_seats(true));
    let all = Table {
        mode: "all",
        ..MINE
    };
    let seen = view(&rig, "s", all, "", &pane);
    let mut want = vec![INBOX.id('a', 3), MINE.id('a', 3), INBOX.id('c', 3)];
    want.extend(MINE.ids(&[('c', 3..=13)]));
    assert_eq!(seen.ids(), want, "{seen:?}");
    assert!(seen.marked().is_empty(), "{seen:?}");
    // 13 closed ones of the inbox and 23 of the outbox, less the newest ten.
    let last = footer(&rig, "s", all, 26, 0);
    assert_eq!(seen.rest, [last], "{seen:?}");
}
