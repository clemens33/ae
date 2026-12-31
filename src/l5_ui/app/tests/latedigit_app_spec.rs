//! A bare choice typed in the app never answers a changed question in silence: twelve families.
//! Oracle: the locked contract of 30 December 2026 (`QB-short-locked.md`, 150b2211). RED, CONTROL:
//! the result on `961292f44`. Records pass the real store and reader, keys the real decoder and
//! `drain`; frames are drawn and dated. Only seat states and running sessions are fixture facts.

use std::sync::mpsc;
use std::time::Duration;

use super::{Answer, Instant, Kind, NEW, ORCH, Rig, SessionEntry, Status, Timestamp, text};
use crate::app::loader::Wake;
use crate::console::input::{ESC_IDLE, Input, Keys};
use crate::console::submit::Draft;
use crate::harness_state::HarnessState::{self, Busy, Idle};

const DIGITS: &str = "Which? 1 red | 2 blue";
const OTHER: &str = "Which? 1 green | 2 grey";
const LETTERS: &str = "Which? a red | b blue";
const STOP: &str = "Stop? 1 no | 2 yes";
/// The first row of a standing question in the chat, and in no other place.
const CARD: &str = "DECISION · waiting-user";
const WIDE: (u16, u16) = (160, 45);
const ALT_O: &str = "\x1bo";
/// The second that the times of the records count from.
const START: i64 = 1_790_748_000;
/// The human's own `2` to the lead, sent from another window.
const ASKED: &str = r#""actor":"console:local","action":"ask","target":"lead","ref":"ae-20260930T060000Z-0000000a","target_slot":"main","target_session":"api","target_server":"/t","target_pane":"%1","target_session_uuid":"0199c0de-1234-4890-abcd-ef0123456789","summary":"2""#;
/// Its second, and the journal record without its time.
type Record = (i64, String);
/// `seat` asks the human `question` in place of what it asked before, or nothing any more.
fn asks(at: i64, seat: &str, question: &str) -> Record {
    let state = ["waiting-user", "working"][usize::from(question.is_empty())];
    let slot = ["main", "worker.0"][usize::from(["colead", "opeer"].contains(&seat))];
    let who = format!(r#""actor":"{seat}","actor_slot":"{slot}","actor_session":"SESSION""#);
    let what = format!(r#""action":"state","ref":"{state}","summary":"{question}""#);
    (at, format!("{who},{what}"))
}
fn says(at: i64) -> Record {
    let record = asks(at, "lead", "older words").1;
    let said = record.replace(r#""state","ref":"waiting-user""#, r#""chat""#);
    (at, said)
}
/// `end` below `rows` sentences, each on a row of its own.
fn long(rows: usize, end: &str) -> String {
    format!("First point. {}{end}", "One more point. ".repeat(rows))
}
/// One column of the app and the journal of its session, turn by turn as the loop runs them.
struct Desk {
    rig: Rig,
    keys: Keys,
    name: &'static str,
    size: (u16, u16),
}
impl Desk {
    /// Browsing `name`, in its panel for the orchestrator, with `records` read and drawn.
    fn browsing(name: &'static str, size: (u16, u16), records: &[Record]) -> Self {
        let mut desk = Self {
            rig: Rig::new(Some("api")),
            keys: Keys::app(),
            name,
            size,
        };
        if name == ORCH {
            desk.rig.open();
        }
        desk.seats([Idle, Idle]);
        desk.land(records);
        desk
    }
    fn writing(name: &'static str, size: (u16, u16), records: &[Record]) -> Self {
        let mut desk = Self::browsing(name, size, records);
        desk.press("\r");
        desk
    }
    /// Writing, with the lead's `question` complete on the screen.
    fn asked(question: &str) -> Self {
        let mut desk = Self::writing("api", WIDE, &[asks(0, "lead", question)]);
        assert!(desk.frame().contains(CARD), "setup: the question is drawn");
        desk
    }
    /// What the last scan says of the lead and the colead of this session.
    fn seats(&mut self, states: [HarnessState; 2]) {
        let mut sessions = self.rig.app.world.sessions.iter_mut();
        let entry = sessions.find(|entry| entry.name == self.name);
        let agents = &mut entry.expect("setup: the session runs").agents;
        for (agent, state) in agents.iter_mut().zip(states) {
            (agent.alive, agent.observed, agent.reason) = (Some(true), state, None);
        }
    }
    fn dir(&self, name: &str) -> std::path::PathBuf {
        self.rig.root.0.join("sessions").join(name)
    }
    /// Append `records` to the journal of session `name` and read it through every stage.
    fn read(&mut self, name: &str, records: &[Record]) -> Answer {
        let store = crate::store::open(&self.dir(name));
        for (at, record) in records {
            let ts = Timestamp::from_epoch(START + at);
            let record = record.replace("SESSION", name);
            let line = format!("{{\"ts\":\"{ts}\",{record}}}\n");
            store.append_event(&line).expect("setup: the journal");
        }
        let mut answer = self.rig.reader.view(name).expect("setup: the read");
        if let Answer::View(read) = &mut answer {
            read.seq += 1000; // Above the rig's own sentinel lanes.
            for item in &mut read.lane.items {
                if let Kind::Asked { gap, .. } = &mut item.kind {
                    *gap = None; // The whole text is known, so the arrow key can bring it back.
                }
            }
        }
        answer
    }
    fn drain(&mut self, read: Vec<Wake>) {
        let (told, wakes) = mpsc::channel();
        for wake in read {
            told.send(wake).expect("setup: the wakes");
        }
        let stays = crate::app::drain(&mut self.rig.app, &mut self.keys, &wakes, &mut None);
        assert!(stays.is_some(), "setup: the app quit");
    }
    fn turn(&mut self, read: Vec<Wake>) -> String {
        self.drain(read);
        self.frame()
    }
    fn frame(&mut self) -> String {
        let drawn = self.rig.frame(self.size.0, self.size.1);
        self.rig.app.frame_shown(Instant::now());
        text(&drawn)
    }
    fn land(&mut self, records: &[Record]) -> String {
        let read = self.read(self.name, records);
        self.turn(vec![Wake::Answer(Box::new(read))])
    }
    fn press(&mut self, typed: &str) -> String {
        self.turn(vec![Wake::Keys(Instant::now(), typed.into())])
    }
    fn input(&mut self) -> &mut Input {
        self.rig.app.writer_input_mut().expect("setup: writing")
    }
    fn newest(&self) -> &str {
        let newest = self.rig.app.notices.last();
        newest.map_or("", |(_, item)| item.body.as_str())
    }
    /// Nothing left for a seat, and `draft` stands in the composer that still writes.
    #[track_caller]
    fn holds(&self, draft: &str) {
        let queued = self.rig.app.queued.iter();
        let queued: Vec<_> = queued.map(|ask| (&ask.seat, &ask.body)).collect();
        assert!(queued.is_empty(), "sent in silence: {queued:?}");
        let kept = self.rig.app.writer_input().map(Input::draft);
        assert_eq!(kept.as_deref(), Some(draft), "the draft");
        assert!(self.rig.deliveries.lock().unwrap().is_empty());
    }
    /// `keys` send nothing, keep `draft` and add one line: what `seat` asks and Enter would send.
    #[track_caller]
    fn warns(&mut self, keys: &str, draft: &str, (seat, question, choice): (&str, &str, &str)) {
        let before = self.rig.app.noticed;
        self.press(keys);
        self.holds(draft);
        let end = format!("Enter sends {choice} to {seat}, Esc keeps the text");
        let mut start = format!("{seat} asks now: {question}");
        if question.is_empty() {
            start = format!("{seat} asks nothing now. {end}");
        }
        let (said, new) = (self.newest(), self.rig.app.noticed - before);
        let fits = said.starts_with(&start) && said.ends_with(&end) && !said.contains("Alt+o");
        assert!(fits && new == 1, "{new} new: {said:?}, not {start:?}");
    }
    /// `keys` send `body` to `seat` at once, and only once even after another Enter.
    #[track_caller]
    fn sends(&mut self, keys: &str, seat: &str, body: &str) {
        let want = [(seat.to_owned(), body.to_owned())];
        self.press(keys);
        let queued = self.rig.app.queued.iter();
        let queued: Vec<_> = queued.map(|q| (q.seat.clone(), q.body.clone())).collect();
        assert_eq!(queued, want, "admitted; {:?}", self.newest());
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && self.rig.deliveries.lock().unwrap().is_empty() {
            let _ = (self.rig.app.deliver(), self.rig.app.land());
            std::thread::sleep(Duration::from_millis(10));
        }
        self.press("\r");
        assert!(self.rig.app.queued.is_empty(), "a second send");
        assert_eq!(*self.rig.deliveries.lock().unwrap(), want);
    }
    /// Enter warns that `seat` now asks `question`, and the next one sends `choice` there once.
    #[track_caller]
    fn warns_once(&mut self, choice: &str, seat: &str, question: &str) {
        self.warns("\r", choice, (seat, question, choice));
        self.sends("\r", seat, choice);
    }
}
/// The lead's question `from` becomes `now` at second `at`, after `first` and before `rest`.
#[track_caller]
fn changes(from: &str, [first, rest]: [&str; 2], (at, now): (i64, &str)) {
    let mut desk = Desk::asked(from);
    desk.press(first);
    desk.land(&[asks(at, "lead", now)]);
    desk.press(rest);
    let draft = format!("{first}{rest}");
    let choice = draft.trim_start_matches("@lead ");
    desk.warns("\r", &draft, ("lead", now, choice));
    assert!(desk.frame().contains("lead asks no"), "painted");
    desk.sends("\r", "lead", choice);
}
/// 1, 4, 7, 8, 9, CONTROL. Kills: a warning on every choice, digit, letter, paste or named seat.
#[test]
fn a_choice_for_the_question_on_the_screen_needs_one_enter() {
    for (size, line, seat, lead, colead) in [
        (WIDE, "1", "lead", DIGITS, ""),
        (WIDE, "a", "lead", LETTERS, ""),
        ((40, 23), "2", "lead", "How many workers?", ""),
        (WIDE, "@colead 1", "colead", DIGITS, STOP),
        (WIDE, "5 workers", "lead", "", ""),
        (WIDE, "y", "lead", LETTERS, ""),
    ] {
        let both = [asks(0, "lead", lead), asks(1, "colead", colead)];
        let mut desk = Desk::writing("api", size, &both);
        desk.press(line);
        desk.sends("\r", seat, line.trim_start_matches("@colead "));
    }
    let mut desk = Desk::browsing("api", WIDE, &[asks(0, "lead", DIGITS)]);
    desk.press("\x1b[200~2\x1b[201~");
    desk.sends("\r", "lead", "2");
}
/// 2, RED: `2` answers a question never seen. Kills: a check that a name in front turns off.
#[test]
fn a_choice_waits_when_the_question_changed_after_the_first_character() {
    changes(DIGITS, ["2", ""], (10, OTHER));
    changes(DIGITS, ["@", "lead 2"], (10, OTHER));
}
/// 3, RED: the lead gets `2` for a question that is gone.
#[test]
fn a_choice_waits_when_its_question_is_gone() {
    changes(DIGITS, ["2", ""], (10, ""));
}
/// 4, RED: the other seat gets `1`, in chat and panel. Kills: a warning that names the first seat.
#[test]
fn a_choice_waits_when_the_line_now_goes_to_the_other_seat() {
    // Both questions are on the screen from the start, or only that of the lead.
    for (name, lead, peer, seen) in [("api", "lead", "colead", 2), (ORCH, "olead", "opeer", 1)] {
        let both = [asks(0, lead, DIGITS), asks(1, peer, STOP)];
        let mut desk = Desk::writing(name, WIDE, &both[..seen]);
        desk.press("1");
        desk.land(&[both[1].clone(), asks(10, lead, "")]);
        desk.warns_once("1", peer, STOP);
        let mut desk = Desk::writing(name, WIDE, &both[..1]);
        desk.press("1");
        desk.seats([Busy, Idle]);
        desk.land(&[asks(10, lead, "")]);
        desk.warns("\r", "1", (peer, "", "1"));
        desk.sends("\r", peer, &format!("(routed to you: {lead} busy)\n1"));
    }
}
/// 5, RED: `2` goes to the repeated question in silence. Kills: a comparison of the words only.
#[test]
fn the_same_words_asked_again_later_are_a_new_question() {
    changes(DIGITS, ["2", ""], (10, DIGITS));
}
/// 5, CONTROL, by ruling. Kills: a count of messages, a journal position in the identity.
#[test]
fn the_same_question_of_the_same_second_needs_one_enter() {
    let mut desk = Desk::asked(DIGITS);
    desk.press("2");
    let ask = (0, ASKED.to_owned());
    desk.land(&[ask, asks(0, "lead", OTHER), asks(0, "lead", DIGITS)]);
    desk.sends("\r", "lead", "2");
    let mut desk = Desk::writing("api", WIDE, &[says(0), asks(20, "lead", DIGITS)]);
    desk.press("2");
    let journal = desk.dir("api").join(crate::store::EVENTS);
    let whole = std::fs::read_to_string(&journal).expect("setup: the journal");
    let last = whole.lines().last().expect("setup: a record");
    std::fs::write(journal, format!("{last}\n")).expect("setup: the cut");
    let drawn = desk.land(&[]);
    assert!(drawn.contains(CARD) && !drawn.contains("older words"));
    desk.sends("\r", "lead", "2");
}
/// Writing below 40 older lines, with the question one page under the window.
fn scrolled() -> Desk {
    let mut records: Vec<_> = (0..40).map(says).collect();
    records.push(asks(50, "lead", DIGITS));
    let mut desk = Desk::writing("api", WIDE, &records);
    let drawn = desk.press("\x1b[5~");
    assert!(!drawn.contains(CARD), "setup: out of the window: {drawn}");
    desk
}
/// 6, RED: `1` goes out at once. Kills: a question seen when it only stands, is cut or folded.
#[test]
fn a_choice_waits_when_its_question_was_not_whole_on_the_screen() {
    let mut desk = scrolled();
    desk.press("1");
    desk.warns_once("1", "lead", DIGITS);
    // Cut at the top, then folded.
    for (rows, size, title, fold) in [(14, (160, 16), false, false), (40, (160, 60), true, true)] {
        let question = asks(0, "lead", &long(rows, DIGITS));
        let mut desk = Desk::writing("api", size, &[question]);
        let drawn = desk.press("1");
        let part = (drawn.contains(CARD), drawn.contains("more lines"));
        assert_eq!(part, (title, fold), "setup: {rows} rows in part: {drawn}");
        desk.warns_once("1", "lead", "First point");
    }
    // The frame that the key was made on is no longer known.
    let mut desk = Desk::asked(DIGITS);
    let made = Instant::now();
    for _ in 0..=crate::app::HISTORY {
        desk.frame();
    }
    desk.turn(vec![Wake::Keys(made, b"1".to_vec())]);
    desk.warns_once("1", "lead", DIGITS);
}
/// 6, CONTROL. Kills: a memory that outlives the cleared draft.
#[test]
fn a_choice_typed_again_with_the_whole_question_on_the_screen_needs_one_enter() {
    let mut desk = scrolled();
    desk.press("1\x15");
    assert!(desk.press("\x1b[6~").contains(CARD), "setup: in the window");
    desk.press("1");
    desk.sends("\r", "lead", "1");
}
/// 7, RED: a bare `5` reaches a lead that asked nothing.
#[test]
fn a_bare_digit_without_a_question_waits_once() {
    let mut desk = Desk::writing("api", WIDE, &[says(0)]);
    desk.press("5");
    desk.warns_once("5", "lead", "");
}
/// 7, CONTROL. Kills: a rule for every line that holds a digit.
#[test]
fn prose_with_a_digit_stays_as_it_is() {
    let mut desk = Desk::writing("api", WIDE, &[says(0)]);
    desk.press("D44 and quota\r");
    desk.holds("D44 and quota");
    assert!(desk.newest().contains("D44 is a board ID"));
    desk.sends("\r", "lead", "D44 and quota");
}
/// 8, RED: `a` goes out as prose. Kills: letters of the present question or of whole ones only.
#[test]
fn an_offered_letter_waits_when_its_question_is_not_the_one_on_the_screen() {
    // The key is made before the end of the question and taken after it; then one frame later.
    let mut desk = Desk::asked(LETTERS);
    let made = Instant::now();
    let ended = Wake::Answer(Box::new(desk.read("api", &[asks(10, "lead", "")])));
    desk.turn(vec![ended, Wake::Keys(made, b"a".to_vec())]);
    desk.warns_once("a", "lead", "");
    changes(LETTERS, ["", "a"], (10, ""));
    changes(LETTERS, ["", "a"], (10, "How many workers?"));
    let mut desk = Desk::writing("api", (160, 16), &[asks(0, "lead", &long(14, LETTERS))]);
    assert!(!desk.press("a").contains(CARD), "setup: shown in part");
    desk.warns_once("a", "lead", "First point");
}
/// 8, CONTROL. Kills: letters kept for the whole app, or by the name of a session.
#[test]
fn a_letter_that_this_session_never_offered_needs_one_enter() {
    // Offered by session `b`, and by the session that had the name `api` before.
    let mut desk = Desk::browsing("api", WIDE, &[asks(0, "lead", LETTERS)]);
    let read = desk.read("b", &[asks(0, "lead", LETTERS)]);
    desk.turn(vec![Wake::Answer(Box::new(read))]);
    desk.rig.record("api", NEW);
    let mark = format!("set-option -t =api: @ae_session_uuid {NEW}");
    desk.rig.command(&mark);
    std::fs::write(desk.dir("api").join(crate::store::EVENTS), "").expect("setup: a new journal");
    desk.rig.refresh(&[]);
    desk.seats([Idle, Idle]);
    desk.land(&[says(2)]);
    desk.press("\r");
    desk.press("a");
    desk.sends("\r", "lead", "a");
}
/// 9, RED: `2` goes out at once. Kills: a memory that stays, or starts, when text comes back.
#[test]
fn a_choice_that_came_back_into_the_draft_waits() {
    for case in ["saved", "kept", "offered", "yanked", "joined", "recalled"] {
        let mut desk = Desk::asked(DIGITS);
        let (mut then, two) = ("", b"2".to_vec());
        match case {
            "saved" => drop(desk.input().resume_unsent(&two)),
            "kept" => drop(desk.input().restore(Draft::Kept(two))),
            "offered" => {
                drop(desk.input().restore(Draft::Offer(two)));
                then = "\r";
            }
            "yanked" => then = "2\x15\x19",
            "joined" => {
                desk.press("1");
                desk.input().put_back(&two);
            }
            _ => {
                desk.land(&[(0, ASKED.to_owned()), asks(0, "lead", DIGITS)]);
                then = "\x1b[A";
            }
        }
        desk.frame();
        desk.press(then);
        // An unsent line comes back in front of what the human types.
        let draft = if case == "joined" { "21" } else { "2" };
        desk.warns_once(draft, "lead", DIGITS);
    }
}
/// 9, RED: `2` answers the next question. Kills: the time of the entry instead of the paste.
#[test]
fn a_paste_that_starts_the_writing_counts_for_the_frame_it_was_made_on() {
    let mut desk = Desk::browsing("api", WIDE, &[asks(0, "lead", DIGITS)]);
    let made = Instant::now();
    desk.land(&[asks(10, "lead", OTHER)]);
    desk.turn(vec![Wake::Keys(made, b"\x1b[200~2\x1b[201~".to_vec())]);
    desk.warns_once("2", "lead", OTHER);
}
/// 10, RED: the first Enter sends. Kills: consent to less than seat, whole words and second.
#[test]
fn a_warning_covers_only_the_question_and_the_seat_that_it_showed() {
    let [one, two] = ["one", "two"].map(|end| format!("{}{end}", "word ".repeat(80)));
    let mut desk = Desk::asked(DIGITS);
    desk.press("1");
    for (at, by, question, seat) in [
        (0, "lead", one.as_str(), "lead"),
        (0, "lead", two.as_str(), "lead"),
        (0, "lead", "", "lead"),
        (0, "colead", STOP, "colead"),
        (0, "lead", STOP, "lead"),
        (0, "lead", DIGITS, "lead"),
        (10, "lead", DIGITS, "lead"),
    ] {
        desk.land(&[asks(at, by, question)]);
        desk.warns("\r", "1", (seat, question, "1"));
    }
    desk.sends("\r", "lead", "1");
}
/// 11, RED: the first Enter sends. Kills: an early Enter, a warning armed after Esc or an edit.
#[test]
fn only_a_new_enter_after_the_shown_warning_sends_and_only_once() {
    let words = ("lead", OTHER, "1");
    let mut desk = Desk::asked(DIGITS);
    desk.press("1");
    desk.land(&[asks(10, "lead", OTHER)]);
    desk.warns("\r\r", "1", words);
    desk.press("\x1b");
    std::thread::sleep(ESC_IDLE);
    desk.turn(Vec::new());
    desk.holds("1");
    // Read after the warning is armed and before its frame is out, then taken after that frame.
    desk.drain(vec![Wake::Keys(Instant::now(), b"\r".to_vec())]);
    assert!(desk.rig.app.warning_unpainted(), "a new warning after Esc");
    let (early, shown) = (Instant::now(), desk.rig.app.noticed);
    desk.frame();
    desk.turn(vec![Wake::Keys(early, b"\r".to_vec())]);
    desk.holds("1");
    assert_eq!(desk.rig.app.noticed, shown, "the early Enter does nothing");
    desk.press("0\x7f");
    desk.warns("\r", "1", words);
    desk.sends("\r\r", "lead", "1");
}
/// `123` to the lead beside a session `123`. With two seats `asking`, the lead turns busy later.
fn numbered(asking: usize) -> Desk {
    let both = [asks(0, "lead", DIGITS), asks(1, "colead", STOP)];
    let mut desk = Desk::writing("api", WIDE, &both[..asking]);
    let sessions = &mut desk.rig.app.world.sessions;
    sessions.push(SessionEntry::new("123", Status::Running));
    desk.press("123");
    desk.seats([[Idle, Busy][asking - 1], Idle]);
    desk
}
/// Enter shows only the warning of today for a name.
#[track_caller]
fn warns_of_the_name(desk: &mut Desk) {
    let before = desk.rig.app.noticed;
    desk.press("\r");
    desk.holds("123");
    assert!(desk.newest().contains("123 is also a session") && desk.rig.app.noticed == before + 1);
}
/// 12, RED: the next key sends. Kills: two warnings, an old Alt+o, one that asks the route again.
#[test]
fn a_changed_question_replaces_the_warning_about_a_session_name() {
    for case in ["gone", "Alt+o", "Alt+o gone", "Alt+o busy", "plain"] {
        let mut desk = numbered(1 + usize::from(case.ends_with("busy")));
        if case != "plain" {
            warns_of_the_name(&mut desk);
        }
        if case.ends_with("gone") {
            desk.rig.app.world.sessions.retain(|s| s.name != "123");
        }
        desk.land(&[asks(10, "lead", OTHER)]);
        let key = ["\r", ALT_O][usize::from(case.starts_with("Alt+o"))];
        desk.warns(key, "123", ("lead", OTHER, "123"));
        desk.press(ALT_O);
        desk.holds("123");
        desk.seats([Idle, Idle]);
        desk.frame();
        desk.sends("\r", "lead", "123");
    }
}
/// 12, CONTROL. Kills: a second warning, a lost Alt+o, a seat guessed again after the first Enter.
#[test]
fn the_warning_about_a_session_name_stays_as_it_is_for_the_same_question() {
    for (asking, key, seat) in [(1, "\r", "lead"), (1, ALT_O, "olead"), (2, ALT_O, "olead")] {
        let mut desk = numbered(asking);
        warns_of_the_name(&mut desk);
        desk.sends(key, seat, "123");
    }
}
/// Writing in the panel while the Settings cover it and the question below them changes.
fn covered() -> Desk {
    let mut desk = Desk::writing(ORCH, WIDE, &[asks(0, "olead", DIGITS)]);
    desk.press("/help\r");
    let drawn = desk.land(&[asks(10, "olead", OTHER)]);
    assert!(!drawn.contains(CARD), "setup: covered: {drawn}");
    desk
}
/// 6, RED: `2` answers a question never seen. Kills: a panel that does not know what covers it.
#[test]
fn a_choice_waits_when_the_settings_covered_its_question_in_the_panel() {
    let mut desk = covered();
    desk.drain(vec![Wake::Keys(Instant::now(), b",".to_vec())]);
    // The Settings are closed, but still on the screen until the next frame.
    let made = Instant::now();
    assert!(desk.frame().contains(CARD), "setup: uncovered");
    desk.turn(vec![Wake::Keys(made, b"2".to_vec())]);
    desk.warns_once("2", "olead", OTHER);
}
/// 6, CONTROL. Kills: a panel that stays without a memory after the Settings.
#[test]
fn a_choice_typed_after_the_settings_uncovered_the_panel_needs_one_enter() {
    let mut desk = covered();
    assert!(desk.press(",").contains(CARD), "setup: uncovered");
    desk.press("2");
    desk.sends("\r", "olead", "2");
}
/// 8, RED: `y` goes out at once. Kills: a letter that counts only when it is known as offered.
#[test]
fn a_letter_typed_before_the_first_frame_waits() {
    let mut desk = Desk {
        rig: Rig::new(Some("api")),
        keys: Keys::app(),
        name: "api",
        size: WIDE,
    };
    desk.seats([Idle, Idle]);
    for typed in ["\r", "y"] {
        desk.drain(vec![Wake::Keys(Instant::now(), typed.into())]);
    }
    desk.warns_once("y", "lead", "");
}
/// A saved clipboard image lands in the draft.
fn image(desk: &mut Desk) {
    let path = desk.dir("api").join("image.png");
    let path = path.to_str().expect("setup: the path");
    assert_eq!(desk.input().image_path(path), Ok(()), "setup: the image");
}
/// 9, RED: `1` goes out at once. Kills: the memory of a draft that was sent or erased before.
#[test]
fn a_choice_waits_when_an_image_started_its_draft_and_only_an_older_one_saw_the_question() {
    for sent in [true, false] {
        let mut desk = scrolled();
        assert!(desk.press("\x1b[6~").contains(CARD), "setup: in the window");
        desk.press("hi");
        if sent {
            desk.sends("\r", "lead", "hi");
            desk.rig.deliveries.lock().unwrap().clear();
        } else {
            desk.press("\x7f\x7f");
        }
        assert!(!desk.press("\x1b[5~").contains(CARD), "setup: hidden");
        image(&mut desk);
        // In front of the image, which the next key then erases.
        desk.press("\x011\x1b[3~");
        assert!(desk.press("\x1b[6~").contains(CARD), "setup: back again");
        desk.warns("\r", "1", ("lead", DIGITS, "1"));
    }
}
/// 9, CONTROL. Kills: an image that always takes the memory away.
#[test]
fn a_choice_typed_before_an_image_that_was_erased_needs_one_enter() {
    let mut desk = Desk::asked(DIGITS);
    desk.press("1");
    image(&mut desk);
    // The image, then the space that parts it from the digit.
    desk.press("\x7f\x7f");
    desk.sends("\r", "lead", "1");
}
/// 11, RED: `2` goes out at once. Kills: a warning that drops the frame of a key not yet taken.
#[test]
fn a_choice_read_before_a_warning_counts_for_the_frame_it_was_made_on() {
    let mut desk = Desk::asked(DIGITS);
    desk.press("5");
    let made = Instant::now();
    let drawn = desk.land(&[asks(10, "lead", OTHER)]);
    assert!(drawn.contains("green"), "setup: the new question: {drawn}");
    let (told, wakes) = mpsc::channel();
    for late in ["\r", "\x15", "2"] {
        let read = Wake::Keys(made, late.into());
        told.send(read).expect("setup: the wakes");
    }
    // The warning about `5` leaves the last two reads for the turn after its frame.
    for draft in ["5", "2"] {
        let stays = crate::app::drain(&mut desk.rig.app, &mut desk.keys, &wakes, &mut None);
        assert!(stays.is_some(), "setup: the app quit");
        desk.holds(draft);
        assert!(desk.newest().starts_with("lead asks now: Which? 1 green"));
        desk.frame();
    }
    desk.warns_once("2", "lead", OTHER);
}

#[test]
fn chatfirst155_two_standing_questions_require_a_confirmed_destination() {
    for (first, last, choice) in [(DIGITS, STOP, "1"), (LETTERS, STOP, "a")] {
        let mut desk = Desk::writing(
            "api",
            WIDE,
            &[asks(0, "lead", first), asks(1, "colead", last)],
        );
        desk.press(choice);
        desk.press("\r");
        desk.holds(choice);
        let line = desk.newest();
        assert!(
            line.contains(&format!("Enter sends {choice} to lead"))
                && line.contains("Esc")
                && line.contains(&format!("@colead {choice}")),
            "{line}"
        );
        desk.sends("\r", "lead", choice);
    }
}
