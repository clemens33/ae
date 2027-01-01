//! What a person reads while a seat waits at a question on its screen (slice jnarrow, rows 2, 5, 6
//! and 8 of its contract).
//!
//! `ae list`, `ae next` and `ae brief` read ONE fact from the session's journal and say it in plain
//! words. So do the chat and the phone desk, which read the same reason of the seat. Real captures
//! of Codex 0.180.0 and synthetic journals, read by the product's own readers; no tmux.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and read real files; the boundary is about what PRODUCT code may reach"
)]

use ae::attention::Reason;
use ae::console::needs;
use ae::desklive::{self, Elapsed};
use ae::digest::{SessionEntry, Status};
use ae::filters::ListArgs;
use ae::harness_state::HarnessState;
use ae::json::Value;
use ae::listing::{self, World};
use ae::session::{AgentRuntime, RecordSnapshot, SessionRuntime};
use ae::time::Timestamp;
use ae::watchdog::human_prompt_class;

use super::cli::OwnedScratch;

const NOW: i64 = 1_798_588_800;
const SESSION: &str = "demo";
const UUID: &str = "0d3a5e00-2222-4222-8222-0000000000aa";
const LAUNCH: &str = "0d3a5e00-2222-4222-8222-0000000000bb";
const EPISODE: &str = "dg-20261229T235430Z-0000000a";

/// The decided words. ae knows only that it cannot read the screen, so they say "may".
const UNREADABLE: &str = "may wait at a question on its screen; look at the pane %7";
const ASKED: &str = "waits at a question: Trust this folder?";
/// What the watchdog and the launch record for the Codex question.
const TRUST: &str = "Trust this folder? — press: enter continue · esc back · ⌃c quit — folder trust: \
                     the pane is too narrow for the folder path, widen it; attach to answer it in the pane";

fn now() -> Timestamp {
    Timestamp::from_epoch(NOW)
}

fn row(age: i64, fields: &[(&str, &str)]) -> String {
    let mut members = vec![(
        "ts".to_owned(),
        Value::str(Timestamp::from_epoch(NOW - age).to_string()),
    )];
    members.extend(
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Value::str(*value))),
    );
    format!("{}\n", Value::Obj(members).render())
}

/// The watchdog's record of a question it knows, on the colead's screen.
fn asked(age: i64, summary: &str) -> String {
    prompt(age, "human-prompt", summary)
}

fn prompt(age: i64, action: &str, summary: &str) -> String {
    row(
        age,
        &[
            ("actor", "watchdog"),
            ("action", action),
            ("target", "colead"),
            ("actor_session", SESSION),
            ("summary", summary),
        ],
    )
}

/// The watchdog's record that it cannot read the colead's screen, which is in pane `%7`.
fn unreadable(age: i64) -> String {
    let summary = format!(
        "cause=unknown-3 start=worker.0:{LAUNCH}:123 start_at=TueDec292354002026 frame={} profile=cx",
        "c7".repeat(32)
    );
    episode(age, "dialog-stuck", &summary)
}

fn episode(age: i64, action: &str, summary: &str) -> String {
    row(
        age,
        &[
            ("actor", "watchdog"),
            ("action", action),
            ("target", "colead"),
            ("target_slot", "worker.0"),
            ("target_session", SESSION),
            ("target_session_id", UUID),
            ("target_pane", "%7"),
            ("ref", EPISODE),
            ("summary", summary),
        ],
    )
}

/// The seat `name` in `slot` declares `state` with `reason`.
fn declared(age: i64, (slot, name): (&str, &str), state: &str, reason: &str) -> String {
    row(
        age,
        &[
            ("actor", name),
            ("actor_slot", slot),
            ("actor_session", SESSION),
            ("actor_session_id", UUID),
            ("action", "state"),
            ("ref", state),
            ("summary", reason),
        ],
    )
}

const LEAD: (&str, &str) = ("main", "lead");
const COLEAD: (&str, &str) = ("worker.0", "colead");

/// One recorded session of a lead and a colead, and what tmux says of their panes.
struct Pair {
    dir: OwnedScratch,
    runtime: SessionRuntime,
}

impl Pair {
    fn new(tag: &str, journal: &[String]) -> Self {
        let dir = OwnedScratch::root("heldwords", tag);
        let meta = format!(
            "schema=2\nmode=local\nsession={SESSION}\nsession_id={UUID}\nlayout=lead-pair\nwork_dir={}\n\
             seat.main=lead\nprofile.main=cl\nlaunch_id.main={LAUNCH}\n\
             seat.worker.0=colead\nprofile.worker.0=cx\nlaunch_id.worker.0={LAUNCH}\n",
            dir.display()
        );
        for (name, text) in [("meta", meta), ("events.jsonl", journal.concat())] {
            std::fs::write(dir.join(name), text).unwrap_or_else(|why| panic!("{name}: {why}"));
        }
        let mut runtime = SessionRuntime::new(Status::Running);
        runtime.agents = [(LEAD.0, "%3"), (COLEAD.0, "%7")]
            .map(|(slot, pane)| AgentRuntime {
                pane_id: Some(pane.to_owned()),
                slot: slot.to_owned(),
                alive: Some(true),
                alert: None,
                observed: HarnessState::Unknown,
            })
            .into();
        Self { dir, runtime }
    }

    fn entry(&self) -> SessionEntry {
        ae::session::entry_for(&self.dir, SESSION, &self.runtime, now(), 1800)
    }

    /// `ae next`: its line, or nothing.
    fn next_line(&self) -> Option<String> {
        ae::next::choose(&World::new(now(), vec![self.entry()])).map(|choice| choice.line())
    }

    fn list(&self, flags: &[&str]) -> String {
        let args = ListArgs::parse(flags).unwrap_or_else(|why| panic!("a flag of ae list: {why}"));
        listing::render(&args, &World::new(now(), vec![self.entry()]))
    }

    /// The colead's row of `ae list --all`.
    fn seat_row(&self) -> String {
        let shown = self.list(&["--all"]);
        let row = shown.lines().find(|line| line.starts_with("  colead "));
        row.unwrap_or_else(|| panic!("a row of the colead: {shown}"))
            .to_owned()
    }

    /// The `needs you:` section of `ae brief`, with one space between its words.
    fn brief(&self) -> String {
        let card = ae::brief::card_for(&self.entry(), &self.dir, None, false, now(), None);
        Self::needs(&ae::brief::render(&[card]))
    }

    /// The same section of `ae brief --full`.
    fn full_brief(&self) -> String {
        let card = ae::brief::full_card_for(&self.entry(), &self.dir, None, false, now(), None);
        Self::needs(&ae::brief::render_full(&[card]))
    }

    fn needs(shown: &str) -> String {
        let (_, section) = shown
            .split_once("\n  needs you:")
            .unwrap_or_else(|| panic!("the section of needs: {shown}"));
        let (first, below) = section.split_once('\n').unwrap_or((section, ""));
        let rows = below.lines().take_while(|line| line.starts_with("    "));
        let words = std::iter::once(first).chain(rows);
        let words: Vec<&str> = words.flat_map(str::split_whitespace).collect();
        words.join(" ")
    }

    /// The rows of the chat's "needs you" section.
    fn chat(&self) -> Vec<needs::Row> {
        let section = needs::fold(&needs::Inputs {
            session: SESSION,
            snapshot: &RecordSnapshot::read(&self.dir),
            entry: &self.entry(),
            runtime: &self.runtime,
            runtime_read: true,
            beat: ae::tmux::Evidence::At(NOW),
            lead_pair: true,
            now: now(),
        });
        section
            .unwrap_or_else(|why| panic!("a settled read: {why}"))
            .rows
    }

    /// The colead's row on the phone desk.
    fn desk(&self) -> String {
        let entry = self.entry();
        let input = desklive::Input {
            entry: &entry,
            dir: None,
            pending: Ok(&[]),
        };
        let rows = desklive::rows(
            &desklive::from_reads(&[input], SESSION, now(), 0),
            Elapsed::Age,
        );
        let row = rows.iter().find(|row| row.starts_with("  colead "));
        row.unwrap_or_else(|| panic!("a row of the colead: {rows:?}"))
            .clone()
    }
}

/// What only ae and the orchestrator read: no surface for a person shows it.
#[track_caller]
fn no_internals(view: &str, shown: &str) {
    for word in ["dg-", "unknown-3", "episode", "cause", "frame", "c7c7"] {
        assert!(!shown.contains(word), "{view} shows {word:?}: {shown}");
    }
}

/// Row 8. RED on `e8612405a`: `next` names nothing, `list --needs-attn` says that nobody needs you,
/// and in the same second `brief` says `dialog stuck: colead (unknown-3, episode dg-…)`.
///
/// Kills: a reason that only one view reads, a second need for the same seat, internal ids.
#[test]
fn an_unreadable_screen_is_one_fact_in_next_list_and_brief() {
    let pair = Pair::new("one-fact", &[unreadable(330)]);
    assert_eq!(
        pair.next_line(),
        Some(format!(
            "demo  attn:blocked  rank:3  colead  {UNREADABLE}\n"
        ))
    );
    let needy = pair.list(&["--needs-attn"]);
    assert!(needy.starts_with("demo "), "the session needs you: {needy}");
    let seat = pair.seat_row();
    assert!(seat.contains(&format!(" · {UNREADABLE}")), "{seat}");
    assert!(!seat.contains("no reason given"), "{seat}");
    assert_eq!(
        pair.brief(),
        format!("colead blocked 5m {UNREADABLE}"),
        "one need"
    );
    for (view, shown) in [("list", needy), ("brief", pair.brief())] {
        no_internals(view, &shown);
    }
}

/// Row 8 on the two other surfaces that read the seat's reason.
///
/// RED on `e8612405a`: the chat has no row, and the desk has no words.
///
/// Kills: a chat row that says "unattributed", and the raw record on the phone.
#[test]
fn the_chat_and_the_phone_desk_say_an_unreadable_screen_in_the_same_words() {
    let pair = Pair::new("chat-desk", &[unreadable(330)]);
    let rows = pair.chat();
    let [row] = rows.as_slice() else {
        panic!("one row, of the colead: {rows:?}");
    };
    assert_eq!(row.seat.name, "colead");
    assert_eq!(row.verdict, needs::Verdict::Reason(Reason::Blocked));
    assert_ne!(row.source, needs::Source::Unattributed);
    assert_eq!(row.detail, UNREADABLE);
    let desk = pair.desk();
    assert!(desk.contains(UNREADABLE), "{desk}");
    no_internals("desk", &desk);
}

/// Control: the mark goes away with the watchdog's own close, in every view.
#[test]
fn a_closed_unreadable_screen_is_quiet_everywhere() {
    let closed = episode(90, "dialog-stuck-cleared", "why=recovered");
    let pair = Pair::new("closed", &[unreadable(330), closed]);
    assert_eq!(pair.next_line(), None);
    assert_eq!(
        pair.list(&["--needs-attn"]),
        "No confirmed requests. ae could not check 2 seats. Run ae list for details.\n",
        "the screens of both seats are unknown here"
    );
    assert!(pair.seat_row().contains(" · no reason given"));
    assert_eq!(pair.brief(), "none recorded");
    assert!(pair.chat().is_empty(), "{:?}", pair.chat());
    let desk = pair.desk();
    assert!(!desk.contains("question"), "{desk}");
}

/// Only the watchdog ends an unreadable screen, as in `ae brief` today: the three views stay one.
/// The seat's own words stay in front.
///
/// RED on `e8612405a`: `next` names nothing.
///
/// Kills: a seat's own record that ends the mark in one view and not in the other.
#[test]
fn the_seats_own_words_do_not_end_an_unreadable_screen() {
    let working = declared(60, COLEAD, "working", "Reading the notes");
    let pair = Pair::new("own-words", &[unreadable(330), working]);
    assert_eq!(
        pair.next_line(),
        Some(format!(
            "demo  attn:blocked  rank:3  colead  {UNREADABLE}\n"
        ))
    );
    let seat = pair.seat_row();
    assert!(
        seat.contains(&format!(" · Reading the notes · 1m · {UNREADABLE}")),
        "{seat}"
    );
    let brief = pair.brief();
    assert!(brief.starts_with("colead blocked 5m "), "{brief}");
    assert!(brief.contains(UNREADABLE), "{brief}");
}

/// Rows 5 and 6. RED on `e8612405a`: the line ends after `colead`, and the list says `no reason given`.
///
/// Kills: a question that stays in memory, and one that outlives its own clear record.
#[test]
fn a_known_question_is_named_in_next_and_list_until_it_is_gone() {
    let pair = Pair::new("known", &[asked(120, TRUST)]);
    assert_eq!(
        pair.next_line(),
        Some(format!("demo  attn:blocked  rank:3  colead  {ASKED}\n"))
    );
    let seat = pair.seat_row();
    assert!(seat.contains(&format!(" · {ASKED} · ")), "{seat}");
    assert!(!seat.contains("no reason given"), "{seat}");
    assert!(!seat.contains("press:"), "only the question: {seat}");

    let gone = "the human-only prompt is gone from the pane";
    let clear = prompt(30, "human-prompt-cleared", gone);
    let pair = Pair::new("known-gone", &[asked(120, TRUST), clear]);
    assert_eq!(pair.next_line(), None, "control: nobody needs you");
    let seat = pair.seat_row();
    assert!(seat.contains(" · no reason given · "), "control: {seat}");
    assert!(!seat.contains("waits at a question"), "control: {seat}");
}

/// Row 6: what the seat declared stays in front, with its age. Row 5: `next` names the question
/// only when the question is why it names the seat.
///
/// RED on `e8612405a`: neither line has the question.
#[test]
fn a_declared_reason_stays_in_front_of_the_question() {
    let blocked = declared(720, COLEAD, "blocked", "Needs the test login");
    let pair = Pair::new("declared", &[blocked, asked(120, TRUST)]);
    let seat = pair.seat_row();
    assert!(
        seat.contains(&format!(" · Needs the test login · 12m · {ASKED}")),
        "{seat}"
    );
    assert_eq!(
        pair.next_line(),
        Some(format!("demo  attn:blocked  rank:3  colead  {ASKED}\n"))
    );

    let port = declared(720, COLEAD, "waiting-user", "Which port?");
    let pair = Pair::new("declared-user", &[port, asked(120, TRUST)]);
    assert_eq!(
        pair.next_line().as_deref(),
        Some("demo  attn:waiting-user  rank:4  colead  Which port?\n"),
        "the seat's own question to you leads"
    );
    let seat = pair.seat_row();
    assert!(
        seat.contains(&format!(" · Which port? · 12m · {ASKED}")),
        "{seat}"
    );
}

/// `next` picks the seat as today, says its own words and never borrows another seat's question.
///
/// RED on `222b7bb77`: the line ends after `lead`.
#[test]
fn next_says_no_question_for_a_seat_that_has_none() {
    let blocked = declared(720, LEAD, "blocked", "Needs the test login");
    let pair = Pair::new("other-seat", &[blocked, asked(120, TRUST)]);
    assert_eq!(
        pair.next_line().as_deref(),
        Some("demo  attn:blocked  rank:3  lead  Needs the test login\n")
    );
}

/// The first seat with the highest reason, in the session that was active last, and its words.
///
/// RED on `222b7bb77`: each line ends after the seat.
/// Kills: the words of the newest declaration, of another seat or of another session.
#[test]
fn next_says_the_words_of_the_seat_that_it_names() {
    let port = declared(720, LEAD, "waiting-user", "Which port?");
    let name = declared(60, COLEAD, "waiting-user", "Which name?");
    let file = declared(30, LEAD, "blocked", "The file data/orders.csv is missing");
    let first = Pair::new("first-seat", &[port, name.replace("name", "file")]);
    let higher = Pair::new("higher-reason", &[name, file.clone()]);
    let missing = Pair::new("missing-file", &[file]);
    let [mut before, mut last] = [&first, &higher].map(Pair::entry);
    (before.last_active_epoch, last.last_active_epoch) = (Some(NOW - 60), Some(NOW));
    last.name = "other".to_owned();
    let both = ae::next::choose(&World::new(now(), vec![before, last]));
    let [first, higher, missing] = [first, higher, missing].map(|pair| pair.next_line());
    let said = [first, higher, missing, both.map(|choice| choice.line())];
    let want = [
        "demo  attn:waiting-user  rank:4  lead  Which port?\n",
        "demo  attn:waiting-user  rank:4  colead  Which name?\n",
        "demo  attn:blocked  rank:3  lead  The file data/orders.csv is missing\n",
        "other  attn:waiting-user  rank:4  colead  Which name?\n",
    ];
    assert_eq!(said, want.map(|line| Some(line.to_owned())));
}

/// A row of `actor` for the colead, under `reference`.
fn told(age: i64, actor: &str, action: &str, reference: &str, summary: &str) -> String {
    let row = episode(age, action, summary).replace(EPISODE, reference);
    row.replace("watchdog", actor)
}

fn colead_asks(words: &str) -> String {
    format!("demo  attn:waiting-user  rank:4  colead  {words}\n")
}

/// Each call reads the journal again. Your direct ask retires the question, and the unfinished
/// `working` row leaves it retired. A new declaration brings words back.
///
/// RED on `222b7bb77`: the ask retires no question there, and the lines end after `colead`.
/// Kills: the words of a retired question or of an older declaration.
#[test]
fn next_says_the_last_stated_words_until_the_seat_declares_again() {
    let port = declared(720, COLEAD, "waiting-user", "Which port?");
    let ask_id = "ae-20261229T235900Z-0000abcd";
    let ask = told(60, "console:local", "ask", ask_id, "Any news?");
    let working = declared(30, COLEAD, "working", "Takes port 8080");
    let name = declared(10, COLEAD, "waiting-user", "Which name?");
    let pair = Pair::new("again", &[]);
    let mut journal = String::new();
    let rows: [&str; 5] = [&port, &ask, working.trim_end(), "\n", &name];
    let said = rows.map(|row| {
        journal.push_str(row);
        let written = std::fs::write(pair.dir.join("events.jsonl"), &journal);
        assert!(written.is_ok(), "setup: {written:?}");
        pair.next_line()
    });
    let first = "Which port?";
    let want = [first, "", "", "", "Which name?"];
    let want = want.map(|words| (!words.is_empty()).then(|| colead_asks(words)));
    assert_eq!(said, want);
}

/// 600 characters are the longest reason that `ae state` writes. Only a longer one is cut.
///
/// RED on `222b7bb77`: no line has words.
/// Kills: a cut by screen cells, a second line, and a control that reaches the terminal.
#[test]
fn next_says_a_whole_reason_on_one_clean_line() {
    let [latin, wide] = ["x", "港"].map(|sign| sign.repeat(600));
    let (long, cut) = ("é".repeat(601), "é".repeat(599) + "…");
    let cases: [(&str, &str); 5] = [
        (&latin, &latin),
        (&wide, &wide),
        (&long, &cut),
        ("Take A  or B?", "Take A  or B?"),
        ("Which\tport?\n\u{1b}Now\u{9b}?", "Which port? Now\u{fffd}?"),
    ];
    let said = cases.map(|(reason, _)| {
        Pair::new("whole", &[declared(720, COLEAD, "waiting-user", reason)]).next_line()
    });
    assert_eq!(said, cases.map(|(_, words)| Some(colead_asks(words))));
}

/// Controls: declared words never explain what ae saw itself, and never stand for a record that ae
/// cannot read whole.
///
/// Kills: words beside a login, a lost seat, a limit, a dead seat or an old wait.
#[test]
fn next_says_no_declared_words_for_another_reason_or_a_damaged_record() {
    let port = declared(720, COLEAD, "waiting-user", "Which port?");
    let blocked = declared(720, COLEAD, "blocked", "Needs the test login");
    let blank = declared(720, COLEAD, "waiting-user", " \t ");
    let old = declared(7_200, LEAD, "waiting-agent", "Waits for the colead");
    let seen = |action, reference: &str, words| told(120, "watchdog", action, reference, words);
    let login = seen("login-suspected", "login:start:1", "may have expired");
    let start = format!("worker.0:{LAUNCH}:123");
    let id = format!("{start} - pending");
    let new = told(900, "watchdog", "conversation-new", &id, "");
    let lost = seen("alert", &start, "seat unreachable — 3 refused deliveries");
    let limit = seen("limit", "", "vendor usage limit reached");
    let [held, asks] = ["blocked  rank:3  colead", "waiting-user  rank:4  colead"];
    // The journal, a fact that the entry must show, and what `next` says.
    let cases: [(&[&str], &str, &str); 6] = [
        (&[&blocked, &login], "login: true", held),
        (&[&new, &blocked, &lost], "seat_unreachable: true", held),
        (&[&port, "{\"ts\": torn\n"], "degraded: true", asks),
        (&[&blank], "WaitingUser", asks),
        (&[&port, &limit], "Which port?", "limit  rank:3  colead"),
        (&[&old, &blocked], "ceiling: true", "blocked  rank:3  lead"),
    ];
    for (journal, fact, line) in cases {
        let mut pair = Pair::new("bare", &[journal.concat()]);
        let entry = format!("{:?}", pair.entry());
        assert!(entry.contains(fact), "setup: {fact}: {entry}");
        let line = Some(format!("demo  attn:{line}\n"));
        assert_eq!(pair.next_line(), line, "{fact}");
        pair.runtime.agents[1].alert = Some(Reason::Dead);
        let dead = pair.next_line();
        assert_eq!(dead.as_deref(), Some("demo  attn:dead  rank:6  colead\n"));
        pair.runtime.agents[1].alert = None;
        // The same journal beside a damaged list of seats, then a sound question beside it.
        let meta = pair.dir.join("meta");
        let text = std::fs::read_to_string(&meta).unwrap_or_default();
        let written = std::fs::write(&meta, text + "a damaged line\n");
        assert!(written.is_ok() && pair.entry().degraded, "setup");
        assert_eq!(pair.next_line(), line, "{fact}, a damaged list");
        let written = std::fs::write(pair.dir.join("events.jsonl"), &port);
        assert!(written.is_ok(), "setup: {written:?}");
        assert_eq!(pair.next_line(), Some(format!("demo  attn:{asks}\n")));
    }
}

/// Control: a dead seat and a stopped session have no question on a screen.
#[test]
fn a_dead_seat_and_a_stopped_session_name_no_question() {
    let journal = [asked(120, TRUST), unreadable(90)];
    let mut dead = Pair::new("dead", &journal);
    for agent in &mut dead.runtime.agents {
        if agent.slot == COLEAD.0 {
            (agent.alive, agent.alert) = (Some(false), Some(Reason::Dead));
        }
    }
    assert_eq!(
        dead.next_line().as_deref(),
        Some("demo  attn:dead  rank:6  colead\n")
    );
    let mut stopped = Pair::new("stopped", &journal);
    stopped.runtime = SessionRuntime::new(Status::Stopped);
    assert_eq!(stopped.next_line(), None);
    for seat in [dead.seat_row(), stopped.seat_row()] {
        assert!(!seat.contains("at a question"), "{seat}");
    }
}

/// The newer record leads, in either order.
///
/// RED on `e8612405a`: no line has words.
#[test]
fn the_newer_of_two_records_names_the_seat() {
    for (tag, journal, words) in [
        (
            "newer-screen",
            [asked(330, TRUST), unreadable(120)],
            UNREADABLE,
        ),
        (
            "newer-question",
            [unreadable(330), asked(120, TRUST)],
            ASKED,
        ),
    ] {
        let line = Pair::new(tag, &journal).next_line().unwrap_or_default();
        assert_eq!(
            line,
            format!("demo  attn:blocked  rank:3  colead  {words}\n"),
            "{tag}"
        );
    }
}

/// The question comes from a vendor's screen: it is cut at 60 characters and cannot steer a terminal.
///
/// RED on `e8612405a`: no line has a question.
#[test]
fn a_question_is_cut_and_cleaned_for_the_terminal() {
    let long = "\u{1b}[31mDo you trust the files in this folder, in every folder below it and in all that come later?\u{7} — press: enter";
    let pair = Pair::new("terminal", &[asked(120, long)]);
    let line = pair.next_line().unwrap_or_default();
    let seat = pair.seat_row();
    for (view, shown) in [
        ("next", line.trim_end_matches('\n')),
        ("list", seat.as_str()),
    ] {
        let (_, question) = shown
            .split_once("waits at a question: ")
            .unwrap_or_else(|| panic!("{view} has a question: {shown:?}"));
        let question = question.split(" · ").next().unwrap_or_default();
        assert!(!shown.contains(char::is_control), "{view}: {shown:?}");
        assert!(
            question.contains("Do you trust the files"),
            "{view}: {question}"
        );
        assert!(question.ends_with('…'), "{view}: {question}");
        assert_eq!(question.chars().count(), 60, "{view}: {question}");
    }
}

/// Codex 0.180.0 asks about a folder that does not fit on one row (`codex-trust/README.md`).
const SEVERAL_ROWS: [(&str, &str); 4] = [
    (
        "two rows at 39 columns",
        include_str!("../fixtures/codex-trust/codex-trust-longpath-0.180.0-39x23.txt"),
    ),
    (
        "two rows at 99 columns",
        include_str!("../fixtures/codex-trust/codex-trust-longpath-0.180.0-99x49.txt"),
    ),
    (
        "four rows at 39 columns",
        include_str!("../fixtures/codex-trust/codex-trust-longpath-rows-0.180.0-39x23.txt"),
    ),
    (
        "a folder with spaces, broken at one",
        include_str!("../fixtures/codex-trust/codex-trust-spacepath-0.180.0-39x23.txt"),
    ),
];

/// Row 2. RED on `e8612405a`: `dialog differs from the measured one (codex 0.167.0): the folder row
/// is not one row under "Folder access"`.
///
/// Kills: a folder that is read from rows which do not prove it, and words that blame the version.
#[test]
fn a_codex_folder_on_several_rows_says_that_the_pane_is_too_narrow() {
    for (label, frame) in SEVERAL_ROWS {
        let prompt = human_prompt_class(frame, "codex").expect("the question is named");
        assert_eq!(prompt.question, "Trust this folder?", "{label}");
        assert_eq!(prompt.trust, None, "{label}: ae never answers it");
        assert_eq!(
            prompt.differs.as_deref(),
            Some("the pane is too narrow for the folder path, widen it"),
            "{label}"
        );
    }
}

/// Control: only a proven wrap blames the width. Every other change keeps the words of today, with
/// the version that ae measured last.
///
/// RED on `e8612405a` for the version alone: it says `codex 0.167.0`.
#[test]
fn any_other_change_of_the_codex_question_keeps_the_measured_words() {
    const SHORT: &str = include_str!("../fixtures/codex-trust/codex-trust-modal-0.180.0-39x23.txt");
    const FOLDER: &str = "  /tmp/codex-trust-probe\n";
    let long = SEVERAL_ROWS[0].1;
    let rows = "  /private/tmp/codex-trust-wrap/north\n  -office/projects/demo\n";
    assert!(SHORT.contains(FOLDER) && long.contains(rows), "setup");
    for (label, frame) in [
        (
            "a second row that had room beside the folder",
            SHORT.replace(FOLDER, &format!("{FOLDER}  another row\n")),
        ),
        (
            "no absolute folder",
            long.replace("  /private", "   private"),
        ),
        (
            "another indent",
            long.replace(
                rows,
                " /private/tmp/codex-trust-wrap/northe\n -office/projects/demo\n",
            ),
        ),
        (
            "letters whose width ae did not measure",
            long.replace("wrap/north", "wrap/nörth"),
        ),
    ] {
        assert!(frame != SHORT && frame != long, "setup: {label}");
        let prompt = human_prompt_class(&frame, "codex").expect("the question is named");
        assert_eq!(prompt.trust, None, "{label}");
        let words = prompt.differs.unwrap_or_default();
        assert!(
            words.starts_with("dialog differs from the measured one (codex 0.180.0): "),
            "{label}: {words}"
        );
    }
}

/// Row 8 beside a line that ae cannot read. `ae brief` names the seat today in that journal, so the
/// damage may silence the seat in no view.
///
/// RED on `e8612405a`: `next` names nothing.
///
/// Kills: a record that is read only from a journal without damage.
#[test]
fn a_damaged_journal_line_silences_no_unreadable_screen() {
    let damaged = "{\"ts\": this line is damaged\n".to_owned();
    let pair = Pair::new("damaged", &[damaged, unreadable(330)]);
    assert!(pair.entry().degraded, "setup: a line is lost");
    assert_eq!(
        pair.next_line(),
        Some(format!(
            "demo  attn:blocked  rank:3  colead  {UNREADABLE}\n"
        ))
    );
    let needy = pair.list(&["--needs-attn"]);
    assert!(needy.starts_with("demo "), "the session needs you: {needy}");
    let seat = pair.seat_row();
    assert!(seat.contains(&format!(" · {UNREADABLE}")), "{seat}");
    for said in [pair.brief(), pair.full_brief()] {
        assert_eq!(said, format!("colead blocked 5m {UNREADABLE}"));
    }
}
