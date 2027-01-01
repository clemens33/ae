//! `/board` on the phone shows the commands to tap at each open decision, so a decision that later
//! messages buried is answered from there.
//!
//! Oracle: the six rulings of lead of 28 December 2026 in `.local/boardtap/brief-tests.md`, never
//! the code. The form of an option line is the one of the decision message, which
//! `decidebuttons_spec` pins. The orchestrator, its board, its journal and the asks are the ones of
//! that spec. Each answer to `/board` goes through the real inbox and the bridge's own send, and
//! the tests read what Telegram got. That Teams knows no `/board` stays pinned by
//! `phoneboard_teams_knows_no_board_and_its_help_names_none`.

use std::sync::mpsc;

use super::super::super::{Word, say};
use super::{
    Accepted, Busy, CHAT, Chat, Fake, Heard, Inbox, Knobs, LINE, ORCH, OWNER, Phone, Policy, Reply,
    STRANGER, SWAPPED, Timestamp, Value, ask_id, assert_answered, assert_sent, commands, desk,
    deskstore, fs, json, store, update,
};
use crate::desk::{Section, backlog};
use crate::telegram::scope::Scope;

/// The most UTF-16 units in one message of the answer today.
const PAGE: usize = 3900;
/// A second decision, without a recommendation.
const OPEN: &str = "D34 | Ship it? 1) yes 2) no";
/// The code of `LINE`. Each code here is the start of `shasum -a 256` of the item's line in the
/// board record, without its line end.
const CODE: &str = "66b5339741";
const LINE_OFFERS: [&str; 2] = [
    "1) deploy /d33_1_66b5339741",
    "2) hold until Monday (recommended) /d33_2_66b5339741",
];
const SWAPPED_OFFERS: [&str; 2] = [
    "1) hold until Monday /d33_1_db893d913d",
    "2) deploy /d33_2_db893d913d",
];
const OPEN_OFFERS: [&str; 2] = ["1) yes /d34_1_01564b52d8", "2) no /d34_2_01564b52d8"];

/// The chat of the bridge, through the bridge's own send.
struct Wire<'a>(&'a Phone);

impl Wire<'_> {
    fn send(&self, word: Word) {
        let mut err = Vec::new();
        say(&self.0.api, word, &mut err).expect("the bridge acts on a word");
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
    }
}

impl Chat for Wire<'_> {
    fn say(&self, text: &str) {
        self.send(Word::Say(text.to_owned()));
    }

    fn say_confirmed(&self, text: &str) -> Accepted {
        let (answer, accepted) = mpsc::channel();
        self.send(Word::SayAndConfirm(text.to_owned(), answer));
        accepted
            .recv()
            .expect("the bridge tells what Telegram said")
    }
}

impl Phone {
    /// The orchestrator sets its board to `input`, which may hold every section.
    fn sets(&mut self, input: &str) {
        self.clock += 10;
        let items = desk::parse_input(input.as_bytes()).expect("a board input");
        let at = Timestamp::from_epoch(self.clock);
        deskstore::set(&self.dir(ORCH.0), items, at, "lead").expect("the board is set");
    }

    /// The messages that Telegram gets when `from` sends `text` in the chat `chat` of the type
    /// `kind`. Telegram finds the commands in plain text, and a button would be a second way to
    /// answer, so no message names a parse mode or a keyboard.
    fn answers(&mut self, from: i64, chat: &str, kind: &str, text: &str) -> Vec<String> {
        self.update += 1;
        let ask = update(self.update, from, kind, text, "").replace(CHAT, chat);
        let found = format!(r#"{{"ok":true,"result":[{ask}]}}"#);
        let inbound = Fake::one(Reply::json(200, &found));
        let policy = Policy::new(CHAT, vec![OWNER.to_string()]);
        let mut inbox = Inbox::new(self.state(), Knobs::default());
        inbox.board = Some((self.root.clone(), Scope::default()));
        let phone: &Self = self;
        let before = phone.fake.requests().len();
        let (wire, nobody) = (Wire(phone), Busy::default());
        let cycle = inbox.poll(&inbound.api(), &policy, phone, &nobody, &wire, phone.clock);
        assert!(cycle.failure.is_none(), "{ask}: {cycle:?}");
        assert_eq!(nobody.0.get(), 0, "{text} asks no session");
        let sent = phone.fake.requests().split_off(before);
        let texts = sent.iter().map(|seen| {
            assert!(seen.path.ends_with("/sendMessage"), "{}", seen.path);
            let body = json::parse(&seen.body).expect("a JSON body");
            let to = body.get("chat_id").map(Value::render);
            assert_eq!(to.as_deref(), Some(CHAT), "{}", seen.body);
            for key in ["parse_mode", "reply_markup"] {
                assert!(body.get(key).is_none(), "{key}: {}", seen.body);
            }
            let text = body.get_str("text").expect("a message has a text");
            text.to_owned()
        });
        texts.collect()
    }

    /// The messages that the owner gets for `/board`.
    fn pages(&mut self) -> Vec<String> {
        self.answers(OWNER, CHAT, "private", "/board")
    }

    /// The one message that the owner gets for `/board` when the board is short.
    #[track_caller]
    fn page(&mut self) -> String {
        let mut pages = self.pages();
        assert_eq!(pages.len(), 1, "one message: {pages:?}");
        pages.remove(0)
    }
}

/// The lines of the item `id` in `page` without their indents: from its id to the next item, the
/// next heading or the live part.
fn item<'a>(page: &'a str, id: &str) -> Vec<&'a str> {
    let start = format!("{id} ");
    let ends = |line: &str| {
        let word = line.split(' ').next().unwrap_or_default();
        let other = word != id && desk::parse_id(word).is_some();
        let heading = Section::ALL.iter().any(|section| section.heading() == line);
        other || heading || line.starts_with("LIVE ")
    };
    page.lines()
        .skip_while(|line| !line.starts_with(&start))
        .take_while(|line| !ends(line))
        .map(str::trim)
        .collect()
}

/// The words of `line` that the phone draws as a command.
fn taps(line: &str) -> impl Iterator<Item = &str> {
    let drawn = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    line.split_whitespace().filter(move |word| {
        word.strip_prefix('/')
            .is_some_and(|name| !name.is_empty() && name.bytes().all(drawn))
    })
}

/// The lines with a command other than the explain command, which only the decision message has.
fn offers<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let offers = |line: &&str| taps(line).any(|tap| !tap.contains("_explain_"));
    lines.into_iter().filter(offers).collect()
}

/// Whether `text` names a command of a decision, also in the middle of a word.
fn names_a_command(text: &str) -> bool {
    let numbered = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
    text.contains("/send_") || text.split("/d").skip(1).any(numbered)
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// No message is over the limit. Each later message starts with an item that had no room in the
/// message before it.
#[track_caller]
fn assert_split_as_today(pages: &[String]) {
    for page in pages {
        assert!(units(page) <= PAGE, "{} units: {page}", units(page));
    }
    for pair in pages.windows(2) {
        let (before, next) = (&pair[0], &pair[1]);
        let id = next.split(' ').next().unwrap_or_default();
        assert!(desk::parse_id(id).is_some(), "starts with an item: {next}");
        // `item` drops the indent of the link and the last line end.
        let first = units(&item(next, id).join("\n")) + 8;
        let full = units(before) + first >= PAGE;
        assert!(full, "{id} had room in the message before: {pages:?}");
    }
}

/// Ruling 1. Red before the code: the page shows the bare text of each item. Wrong implementations
/// caught: a code that is not the one of the decision message, a recommendation at each option or
/// at none, a command at another option, a free question without its hint, and a command or a hint
/// at an item that is no decision.
#[test]
fn boardtap_each_open_decision_shows_the_commands_of_its_message() {
    let mut phone = Phone::new("page");
    phone.sets(&format!(
        "DECIDE\nD7 | Which name do you want?\n\
         D33 | Deploy <b>fix</b> & go? 1) deploy 2) hold until Monday (recommend 2) #fix \
         | https://example.test/plan?a=1&b=2 | /srv/notes/plan.html\n{OPEN}\n\
         RUNNING\nR1 | Which way? 1) left 2) right (recommend 1)\n"
    ));
    let cards = phone.passes();
    assert_eq!(cards.len(), 3, "one message for each decision: {cards:?}");
    let page = phone.page();
    let none: [&str; 0] = [];
    let deploy = [
        "1) deploy /d33_1_03bdf426c0",
        "2) hold until Monday (recommended) /d33_2_03bdf426c0",
    ];
    for (id, question, want) in [
        ("D7", "Which name do you want?", &none[..]),
        ("D33", "Deploy <b>fix</b> & go?", &deploy[..]),
        ("D34", "Ship it?", &OPEN_OFFERS[..]),
    ] {
        let lines = item(&page, id);
        let first = lines.first().copied().unwrap_or_default();
        assert!(first.starts_with(&format!("{id} {question}")), "{page}");
        assert_eq!(offers(lines.iter().copied()), want, "{id}: {page}");
        let name = format!("] lead Decision {id}\n");
        let card = cards.iter().find(|card| card.contains(&name));
        let card = card.expect("the decision message of the item");
        assert_eq!(offers(card.lines()), want, "{id}: {card}");
        let mut tapped = lines.iter().flat_map(|line| taps(line));
        assert!(tapped.all(|tap| card.contains(tap)), "{id}: {page}");
    }
    let hint = "Type D7 <answer>.";
    assert!(item(&page, "D7").contains(&hint), "{page}");
    assert_eq!(page.matches("<answer>").count(), 1, "one hint: {page}");
    assert!(!page.contains("_explain_"), "{page}");
    let running = ["R1 Which way? 1) left 2) right (recommend 1)"];
    assert_eq!(item(&page, "R1"), running, "{page}");
}

/// Ruling 1, the choice in the words of the bridge's own refusal, `answered: 1) deploy`. Red before
/// the code: the page tells no answer. Wrong implementations caught: a command that stays at an
/// answered decision, one answer that closes every decision, and an answer that outlives its
/// question.
#[test]
fn boardtap_an_answered_decision_shows_its_choice_and_no_command() {
    let mut phone = Phone::new("chosen");
    phone.board(&[LINE, OPEN]);
    assert_eq!(phone.sends("D33 1").asked.as_deref(), Some("D33 1"));
    let page = phone.page();
    let answered = item(&page, "D33").join("\n");
    let told = answered.to_lowercase().contains("answered: 1) deploy");
    assert!(told, "the choice: {page}");
    assert!(!names_a_command(&answered), "{page}");
    assert_eq!(offers(item(&page, "D34")), OPEN_OFFERS, "{page}");

    phone.board(&[SWAPPED, OPEN]);
    let page = phone.page();
    assert_eq!(offers(item(&page, "D33")), SWAPPED_OFFERS, "{page}");
    assert!(!page.to_lowercase().contains("answered"), "{page}");
}

/// Ruling 1, "journal proof". Without a proof the open item on the board decides, as it does for a
/// tap. Red before the code: the page has no command. Wrong implementations caught: a choice that
/// the journal does not prove, and a damaged journal that takes the commands away.
#[test]
fn boardtap_without_a_proof_in_the_journal_the_commands_stay() {
    for lost in ["the opening", "the words", "a readable row"] {
        let mut phone = Phone::new("no-proof");
        phone.board(&[LINE]);
        assert_eq!(phone.sends("D33 1").asked.as_deref(), Some("D33 1"));
        let journal = phone.dir(ORCH.0).join(store::EVENTS);
        let whole = fs::read_to_string(&journal).expect("the journal");
        if lost == "the words" {
            let body = phone.body_file(&ask_id(phone.update));
            fs::remove_file(body).expect("the stored words");
        } else if lost == "the opening" {
            let opening = |row: &&str| row.contains(r#""action":"desk""#);
            assert_eq!(whole.lines().filter(opening).count(), 1, "{whole}");
            let rows = whole.split_inclusive('\n').filter(|row| !opening(row));
            fs::write(&journal, rows.collect::<String>()).expect("the trimmed journal");
        } else {
            fs::write(&journal, format!("{whole}{{\n")).expect("the damaged journal");
        }
        let page = phone.page();
        assert_eq!(offers(item(&page, "D33")), LINE_OFFERS, "{lost}: {page}");
        let told = page.to_lowercase().contains("answered");
        assert!(!told, "{lost}: {page}");
    }
}

/// Ruling 2. No pass of the board runs before the tap, so no decision message was sent and none is
/// recorded. Red before the code: the page has no command. Wrong implementations caught: a command
/// that works only after the decision message, a tap that only offers a second step, a send command
/// on the page, a second answer, and an old page that answers a changed or closed question.
#[test]
fn boardtap_a_command_of_the_page_is_valid_at_once_and_is_no_second_way_to_answer() {
    let mut phone = Phone::new("tap");
    phone.board(&[LINE]);
    let page = phone.page();
    assert_eq!(offers(item(&page, "D33")), LINE_OFFERS, "{page}");
    assert!(!page.contains("/send_"), "{page}");

    let [tap, send, _] = commands(CODE);
    assert_sent(&phone.sends(&tap), "D33 2", "hold until Monday");

    let page = phone.page();
    let answered = item(&page, "D33").join("\n");
    assert!(!names_a_command(&answered), "{page}");
    for command in [&tap, &send] {
        assert_answered(&phone.sends(command), "2) hold until Monday");
    }

    phone.board(&[SWAPPED]);
    let changed = format!("Nothing was sent. D33 changed.\n{}", phone.card());
    assert_eq!(phone.sends(&tap), Heard::only(&changed));
    phone.board(&[]);
    let closed = Heard::only("Nothing was sent. D33 is closed.");
    assert_eq!(phone.sends(&tap), closed);
}

/// Ruling 4. Red before the code: without the commands this board is one message. The limit falls at
/// five places, 50 units apart. Wrong implementations caught: a cut at the limit, the commands of a
/// decision in another message than its question, a message for each decision, and a message over
/// the limit, which the bridge's send would cut.
#[test]
fn boardtap_a_long_board_never_cuts_a_decision_and_splits_as_today() {
    for longer in [0, 50, 100, 150, 200] {
        let mut phone = Phone::new("long");
        let lines: Vec<String> = (1..=12)
            .map(|n| {
                let options: Vec<String> = (1..=9).map(|k| format!("{k}) o{n}{k}")).collect();
                let options = options.join(" ");
                let path = "p".repeat(if n == 1 { 70 + longer } else { 70 });
                format!("D{n} | Is it {n}? {options} (recommend 9) | https://example.test/{path}")
            })
            .collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        phone.board(&lines);
        let cards = phone.passes();
        let pages = phone.pages();
        assert!(pages.len() > 1, "more than one message: {pages:?}");
        for n in 1..=12 {
            let id = format!("D{n}");
            let name = format!("] lead Decision {id}\n");
            let card = cards.iter().find(|card| card.contains(&name));
            let want = offers(card.expect("the decision message").lines());
            assert_eq!(want.len(), 9, "a command for each option: {card:?}");
            let shows = |page: &&String| !item(page, &id).is_empty();
            let found: Vec<&String> = pages.iter().filter(shows).collect();
            let [page] = found.as_slice() else {
                panic!("{id} stands in {} messages: {pages:?}", found.len());
            };
            assert_eq!(offers(item(page, &id)), want, "{id}, {longer}: {page}");
        }
        assert_split_as_today(&pages);
    }
}

/// Ruling 3. Green before the code as well: the pin has no command today. Wrong implementations
/// caught: a renderer that both boards share, and an edit of the pin because of an answer.
#[test]
fn boardtap_the_pinned_board_keeps_its_text() {
    let mut phone = Phone::new("pin");
    phone.board(&[LINE, "D7 | Which name do you want?"]);
    phone.passes();
    assert_eq!(phone.sends("D33 1").asked.as_deref(), Some("D33 1"));
    phone.page();
    phone.passes();
    let bodies = phone.fake.requests();
    let bodies = bodies
        .iter()
        .map(|seen| json::parse(&seen.body).expect("a JSON body"));
    // Of all messages to the chat, only the pin is HTML.
    let pins: Vec<String> = bodies
        .filter(|body| body.get_str("parse_mode") == Some("HTML"))
        .map(|body| body.get_str("text").expect("a board text").to_owned())
        .collect();
    let want = "<b>BOARD</b>  updated 09:00 UTC\n\n<b>DECIDE</b>\n\
                D7 Which name do you want?\n\
                D33 Deploy the fix now? 1) deploy 2) hold until Monday (recommend 2)\n  \
                <a href=\"https://example.test/plan\">example.test/plan</a>";
    assert_eq!(pins, [want]);
}

/// Ruling 5. Green before the code as well: the answer is the backlog as its input. A parked item
/// can read like a decision, and no command answers it.
#[test]
fn boardtap_the_backlog_stays_a_list_without_commands() {
    let mut phone = Phone::new("parked");
    phone.board(&[LINE]);
    let input = "BACKLOG\nB1 | Ship it? 1) yes 2) no (recommend 1)\n\
                 B2 | Which name do you want? | https://example.test/names\n";
    let drafts = backlog::parse_input(input.as_bytes()).expect("a backlog input");
    let at = Timestamp::from_epoch(phone.clock);
    deskstore::set_backlog_with_sync(&phone.dir(ORCH.0), drafts, at, "lead", |_| Ok(()))
        .expect("the backlog is set");
    let pages = phone.answers(OWNER, CHAT, "private", "/board backlog");
    assert_eq!(pages, [input]);
}

/// Ruling 6. Green before the code as well: whoever may not tap a command cannot read `/board`.
#[test]
fn boardtap_a_chat_or_sender_that_may_not_tap_gets_no_page() {
    let mut phone = Phone::new("others");
    phone.board(&[LINE]);
    for (from, chat, kind) in [
        (STRANGER, CHAT, "private"),
        (OWNER, CHAT, "group"),
        (OWNER, CHAT, "supergroup"),
        (OWNER, "-1009876543210", "private"),
    ] {
        let sent = phone.answers(from, chat, kind, "/board");
        assert!(sent.is_empty(), "{from} in {kind} {chat}: {sent:?}");
    }
    assert!(phone.page().contains("D33 Deploy the fix now?"));
}

/// Ruling 6, the one place where `/board` can be read and every command is refused: an orchestrator
/// without a lead pair. Its decisions send no message with commands either. Green before the code
/// as well. Wrong implementation caught: commands on the page of every orchestrator.
#[test]
fn boardtap_an_orchestrator_that_takes_no_ask_shows_its_decisions_without_a_command() {
    let mut phone = Phone::new("no-ask");
    phone.pair.clear();
    phone.board(&[LINE]);
    let [show, send, _] = commands(CODE);
    for command in [&show, &send] {
        let heard = phone.sends(command);
        let refused = |said: &String| said.contains("cannot be asked");
        let told = heard.said.len() == 1 && heard.said.iter().all(refused);
        assert!(heard.asked.is_none() && told, "{command}: {heard:?}");
    }
    let page = phone.page();
    assert!(page.contains("D33 Deploy the fix now?"), "{page}");
    assert!(!names_a_command(&page), "{page}");
}

/// Only the opening of this incarnation counts, even when the words change.
/// The live fleet samples its own clock. The inbox takes the injected clock.
#[test]
fn phonewait201_board_dates_each_open_decision_from_its_addition() {
    let mut phone = Phone::new("waiting");
    let now = phone.clock;
    phone.clock = now - 2 * 86_400 - 900;
    phone.board(&[LINE, OPEN, "D7 | First question?"]);
    phone.clock = now - 3 * 3600 - 300;
    phone.board(&[LINE, OPEN]);
    phone.clock = now - 740;
    phone.board(&[LINE, "D34 | Change the plan?", "D7 | Second question?"]);
    phone.clock = now - 10;
    phone.board(&[
        LINE,
        "D34 | Change the plan?",
        "D7 | Second question?",
        "D8 | Fresh?",
    ]);
    let page = phone.page();
    for (id, age) in [
        ("D33", "waits 2 days"),
        ("D34", "waits 2 days"),
        ("D7", "waits 12 min"),
    ] {
        assert!(item(&page, id).join(" ").contains(age), "{id}: {page}");
    }
    assert!(!item(&page, "D8").join(" ").contains("waits"), "{page}");
    phone.clock = now + 60;
    assert_eq!(phone.sends("D33 1").asked.as_deref(), Some("D33 1"));
    let page = phone.page();
    assert!(
        item(&page, "D33")
            .join(" ")
            .to_lowercase()
            .contains("answered:"),
        "{page}"
    );
    assert!(!item(&page, "D33").join(" ").contains("waits"), "{page}");
    assert!(
        item(&page, "D34").join(" ").contains("waits 2 days"),
        "{page}"
    );
}

#[test]
fn phonewait201_a_board_without_a_proven_opening_shows_no_wait() {
    let mut phone = Phone::new("lost-age");
    let now = phone.clock;
    phone.clock = now - 11_000;
    phone.board(&[LINE]);
    phone.clock = now;
    let journal = phone.dir(ORCH.0).join(store::EVENTS);
    let first = fs::read(&journal).expect("the addition");
    let page = phone.page();
    assert!(item(&page, "D33").join(" ").contains("waits 3 h"), "{page}");
    phone.board(&[OPEN]);
    let removed = fs::read(&journal).expect("the removal");
    phone.clock -= 9; // The newest audit still explains the stamp within one second.
    phone.board(&[LINE, OPEN]);
    for history in [removed, first, Vec::new()] {
        fs::write(&journal, history).expect("lose the latest addition");
        let page = phone.page();
        assert!(page.contains("D33 "), "{page}");
        assert!(!page.contains("waits "), "{page}");
    }
    phone.clock = now + 3600;
    phone.board(&[LINE, OPEN, "D7 | Tomorrow?"]);
    phone.clock = now;
    let page = phone.page();
    assert!(page.contains("D7 ") && !page.contains("waits "), "{page}");
}
