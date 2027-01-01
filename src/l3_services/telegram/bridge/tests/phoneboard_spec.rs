//! Frozen phoneboard acceptance: the phone shows the whole board, tells the age of a line that
//! stands still, keeps links short, and names no command that it refuses.
//!
//! Oracle: the ruled contract `.local/brief-phoneboard.md` of 27 December 2026, items 1 to 3 and
//! its invariant, never the code. `/board` goes through the real inbound thread and the real pump,
//! against the loopback Telegram and a private tmux server. The pin goes through the bridge's own
//! board pass with an injected clock. The real `desk` writer makes each board and its journal.
//! Item 4, the receipt of a sent relay, is in `relay/phoneboard_receipt_spec.rs`.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the acceptance test owns its files and its private tmux socket"
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::{MENU, Relay, board_pass_with, pump, spawn_inbound};
use super::desk_bridge_spec::{Fixture, ORDINARY, SEAT};
use super::{Knobs, Paths, RunningSession, Seat};
use crate::desk::{self, backlog};
use crate::deskstore;
use crate::json::{self, Value};
use crate::session_tmux::{Op, argv};
use crate::telegram::Api;
use crate::telegram::desk::Machine;
use crate::telegram::inbound::Policy;
use crate::telegram::routing::{self, Inbound, Route, Sticky, World};
use crate::telegram::scope::Scope;
use crate::telegram::tests::{CHAT, Fake, Reply};
use crate::time::Timestamp;
use crate::transport::run_tmux_op;

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
/// 2026-11-20T09:00:00Z. On a full hour, a rule that rounds to the clock and a rule that counts
/// from the change give the same age, so the tests leave that choice open.
const NOW: i64 = 1_795_165_200;
/// Telegram's limit for one message: UTF-16 units of the text that is left after its markup.
const LIMIT: usize = 4096;
/// The longest label that still counts as a short name for a link.
const SHORT: usize = 40;
const OWNER: &str = "42";
const STRANGER: &str = "43";
const PATIENCE: Duration = Duration::from_secs(20);
const SEAT_ID: &str = "0199c0de-5555-4890-abcd-ef0123456789";
const ORDINARY_ID: &str = "0199c0de-4444-4890-abcd-ef0123456789";

// ─── what the phone shows ────────────────────────────────────────────────

/// One link of an HTML message.
#[derive(Debug)]
struct Link {
    /// What it opens.
    target: String,
    /// The words the phone shows for it.
    label: String,
    /// Where the label ends in the text of its message.
    end: usize,
}

/// One message as the phone shows it.
#[derive(Debug)]
struct Shown {
    /// The text without its markup.
    text: String,
    /// The links of an HTML message. `None` for plain text.
    links: Option<Vec<Link>>,
}

impl Shown {
    /// Read a `sendMessage` or `editMessageText` body. HTML that Telegram refuses is a failure.
    fn of(body: &Value) -> Self {
        let raw = body.get_str("text").expect("a message has a text");
        if body.get_str("parse_mode") != Some("HTML") {
            return Self {
                text: raw.to_owned(),
                links: None,
            };
        }
        let (mut text, mut links) = (String::new(), Vec::new());
        // Each open tag: its name, what it opens and where its label starts.
        let mut open: Vec<(&str, String, usize)> = Vec::new();
        let mut rest = raw;
        while let Some(at) = rest.find('<') {
            text.push_str(&unescape(&rest[..at]));
            let (tag, after) = rest[at + 1..].split_once('>').expect("a tag closes");
            rest = after;
            if let Some(name) = tag.strip_prefix('/') {
                let (opened, target, from) = open.pop().expect("a tag that is open");
                assert_eq!(opened, name, "the tags nest: {raw}");
                if opened == "a" {
                    links.push(Link {
                        target,
                        label: text[from..].to_owned(),
                        end: text.len(),
                    });
                }
            } else {
                let name = tag.split(' ').next().unwrap_or_default();
                let known = ["a", "b", "strong", "i", "em", "u", "s", "code", "pre"];
                assert!(known.contains(&name), "Telegram knows no <{tag}>: {raw}");
                let target = tag
                    .strip_prefix("a href=\"")
                    .and_then(|target| target.strip_suffix('"'))
                    .map(unescape)
                    .unwrap_or_default();
                open.push((name, target, text.len()));
            }
        }
        text.push_str(&unescape(rest));
        assert!(open.is_empty(), "every tag closes: {raw}");
        Self {
            text,
            links: Some(links),
        }
    }

    /// Where each link of this message that opens `target` ends in the text. The phone makes a
    /// link of a whole address in plain text.
    fn ends_of(&self, target: &str) -> Vec<usize> {
        self.links.as_ref().map_or_else(
            || {
                let found = self.text.match_indices(target);
                found.map(|(at, _)| at + target.len()).collect()
            },
            |links| {
                let ours = links.iter().filter(|link| link.target == target);
                ours.map(|link| link.end).collect()
            },
        )
    }

    fn refused(&self) -> bool {
        self.text.starts_with("Unknown command")
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let (entity, after) = rest[at + 1..].split_once(';').expect("an entity closes");
        out.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            other => panic!("Telegram knows no &{other}; in {text:?}"),
        });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Every text of the Bot API calls `methods`, oldest first.
fn shown(fake: &Fake, methods: &[&str]) -> Vec<Shown> {
    fake.requests()
        .iter()
        .filter(|seen| methods.iter().any(|method| seen.path.ends_with(method)))
        .map(|seen| Shown::of(&json::parse(&seen.body).expect("a JSON body")))
        // A decision also sends a message of its own.
        .filter(|post| !post.text.starts_with("[review-seat] lead Decision D"))
        .collect()
}

fn joined(posts: &[Shown]) -> String {
    let texts: Vec<&str> = posts.iter().map(|post| post.text.as_str()).collect();
    texts.join("\n")
}

/// The whole hours that the line of `item` ends with, or `None` when the line ends with `item`.
/// Any other end is a failure, so an age in other words cannot pass as no age.
fn age_of(text: &str, item: &str) -> Option<i64> {
    let (_, end) = text
        .lines()
        .find_map(|line| line.split_once(item))
        .unwrap_or_else(|| panic!("no line with {item}: {text}"));
    if end.trim().is_empty() {
        return None;
    }
    let hours = end
        .rsplit_once("unchanged ")
        .and_then(|(_, age)| age.strip_suffix(" h"))
        .and_then(|hours| hours.parse().ok());
    Some(hours.unwrap_or_else(|| panic!("{item} ends with {end:?}: {text}")))
}

/// No message is over the limit. Each of `items`, a text and its link, stands once and whole in
/// one message: its text, then its own link, and no other item between the two.
fn assert_each_item_keeps_its_link(posts: &[Shown], items: &[(String, String)]) {
    for post in posts {
        let units = post.text.encode_utf16().count();
        assert!(units <= LIMIT, "one message has {units} units");
    }
    for (text, link) in items {
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        for (number, post) in posts.iter().enumerate() {
            let found = post.text.match_indices(text.as_str());
            starts.extend(found.map(|(at, _)| (number, at)));
            ends.extend(post.ends_of(link).into_iter().map(|at| (number, at)));
        }
        let ([(message, start)], [(linked, end)]) = (starts.as_slice(), ends.as_slice()) else {
            panic!("{text} starts at {starts:?} and its link ends at {ends:?}");
        };
        assert_eq!(message, linked, "{text} and its link are in one message");
        let block = posts[*message].text.get(*start..*end).unwrap_or_default();
        let inside: Vec<&String> = items
            .iter()
            .map(|(other, _)| other)
            .filter(|other| block.contains(other.as_str()))
            .collect();
        assert_eq!(inside, [text], "from {text} to its link: {block:?}");
    }
}

// ─── boards ──────────────────────────────────────────────────────────────

/// `lines`, each `ID | text | link`, as the input of `desk set`.
fn input(lines: &[&str]) -> String {
    let mut out = String::new();
    for (letter, heading) in [
        ('D', "DECIDE"),
        ('C', "COMING"),
        ('R', "RUNNING"),
        ('W', "WAITING ON OTHERS"),
        ('L', "LINKS"),
    ] {
        let items: Vec<_> = lines
            .iter()
            .filter(|line| line.starts_with(letter))
            .collect();
        if !items.is_empty() {
            writeln!(out, "{heading}").expect("a heading");
        }
        for item in items {
            writeln!(out, "{item}").expect("an item");
        }
    }
    out
}

/// The orchestrator of `dir` sets its board to `lines` at `at`.
fn set_board(dir: &Path, at: i64, lines: &[&str]) {
    let items = desk::parse_input(input(lines).as_bytes()).expect("a board input");
    deskstore::set(dir, items, Timestamp::from_epoch(at), "lead").expect("the board is set");
}

/// The orchestrator of `dir` sets its backlog to `lines` at `at`.
fn set_backlog(dir: &Path, at: i64, lines: &[String]) {
    let text = format!("BACKLOG\n{}\n", lines.join("\n"));
    let drafts = backlog::parse_input(text.as_bytes()).expect("a backlog input");
    let at = Timestamp::from_epoch(at);
    deskstore::set_backlog_with_sync(dir, drafts, at, "lead", |_| Ok(()))
        .expect("the backlog is set");
}

// ─── the pin, with an injected clock ─────────────────────────────────────

/// One running orchestrator seat, proved without tmux.
struct OneSeat(PathBuf);

impl World for OneSeat {
    fn running(&self) -> Vec<RunningSession> {
        vec![RunningSession {
            name: SEAT.to_owned(),
            dir: self.0.clone(),
            session_id: SEAT_ID.to_owned(),
            meta_agent: true,
            main: None,
            agents: Vec::new(),
            pair: Vec::new(),
            last_active: None,
        }]
    }

    fn seat(&self) -> Seat {
        Seat::Held {
            name: SEAT.to_owned(),
            dir: self.0.clone(),
        }
    }
}

/// The board of one seat and the pin the bridge makes of it.
struct Pinned {
    root: PathBuf,
    items: BTreeMap<String, String>,
    fake: Fake,
    api: Api,
    machine: Machine,
}

impl Pinned {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "ae-phoneboard-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("seat")).expect("the seat directory");
        fs::create_dir(root.join("bridge")).expect("the bridge state");
        let fake = Fake::start(vec![Reply::ok()]);
        Self {
            items: BTreeMap::new(),
            api: fake.api(),
            fake,
            machine: Machine::new(root.join("bridge")),
            root,
        }
    }

    fn seat(&self) -> PathBuf {
        self.root.join("seat")
    }

    fn journal(&self) -> PathBuf {
        self.seat().join(crate::store::EVENTS)
    }

    /// At `at` the orchestrator adds or changes `lines` and removes the ids `gone`.
    fn change(&mut self, at: i64, lines: &[&str], gone: &[&str]) {
        for line in lines {
            let (id, _) = line.split_once(" | ").expect("an item line");
            self.items.insert(id.to_owned(), (*line).to_owned());
        }
        self.items.retain(|id, _| !gone.contains(&id.as_str()));
        let lines: Vec<&str> = self.items.values().map(String::as_str).collect();
        set_board(&self.seat(), at, &lines);
    }

    /// The bridge starts again and knows only what is on disk.
    fn restart(&mut self) {
        self.machine = Machine::new(self.root.join("bridge"));
    }

    fn pass(&mut self, now: i64) {
        let world = OneSeat(self.seat());
        let mut err = Vec::new();
        board_pass_with(&self.api, &world, None, &mut self.machine, now, &mut err);
    }

    /// Every text the pin showed, oldest first.
    fn texts(&self) -> Vec<Shown> {
        shown(&self.fake, &["/sendMessage", "/editMessageText"])
    }

    fn last(&self) -> Shown {
        self.texts().pop().expect("the pin shows the board")
    }

    /// The age the pin tells now for the item `id`.
    fn age(&self, id: &str) -> Option<i64> {
        age_of(&self.last().text, &self.items[id].replacen(" | ", " ", 1))
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Item 2. Wrong implementations caught: the age of the whole board, an age counted from the
/// first opening of an id that came back or from before a change, an age on DECIDE or LINKS, a
/// limit of more than 12 hours, and a backlog change read as a board change.
#[test]
fn phoneboard_a_line_that_stands_still_ends_with_its_whole_hours() {
    let mut pin = Pinned::new("ages");
    let first = [
        "D1 | choose",
        "C1 | coming",
        "R2 | first words",
        "R3 | first words",
        "R4 | same words",
        "W1 | waiting",
        "L1 | notes",
    ];
    pin.change(NOW - 100 * HOUR, &first, &[]);
    pin.change(NOW - 70 * HOUR - 59 * MINUTE, &["R1 | running"], &[]);
    pin.change(NOW - 50 * HOUR, &[], &["R4"]);
    pin.change(NOW - 30 * HOUR, &["C1 | coming later"], &[]);
    pin.change(NOW - 20 * HOUR, &["R4 | same words"], &[]);
    pin.change(NOW - 12 * HOUR, &["R2 | second words"], &[]);
    pin.change(NOW - 12 * HOUR + 1, &["R3 | second words"], &[]);
    set_backlog(&pin.seat(), NOW - HOUR, &["B1 | parked".to_owned()]);
    pin.pass(NOW);

    for (id, age) in [
        ("C1", Some(30)),
        ("R1", Some(70)),
        ("R2", Some(12)),
        ("R4", Some(20)),
        ("W1", Some(100)),
        ("D1", None),
        ("R3", None),
        ("L1", None),
    ] {
        assert_eq!(pin.age(id), age, "{id}");
    }
}

/// Item 2: "only when the journal proves the age". Each case hides one change from the reader, so
/// a line that still told an age could tell a false one.
#[test]
fn phoneboard_an_age_needs_its_proof_in_the_journal() {
    let ages = |tag: &str, damage: &dyn Fn(&mut Pinned)| {
        let mut pin = Pinned::new(tag);
        pin.change(NOW - 70 * HOUR, &["R1 | running", "W1 | waiting"], &[]);
        pin.change(NOW - 40 * HOUR, &["W1 | waiting longer"], &[]);
        pin.change(NOW - 30 * HOUR, &["C1 | coming"], &[]);
        damage(&mut pin);
        pin.pass(NOW);
        ["C1", "R1", "W1"].map(|id| pin.age(id))
    };
    let rewrite = |pin: &Pinned, make: &dyn Fn(&[&str]) -> String| {
        let whole = fs::read_to_string(pin.journal()).expect("the journal");
        let rows: Vec<&str> = whole.split_inclusive('\n').collect();
        fs::write(pin.journal(), make(&rows)).expect("the damaged journal");
    };

    assert_eq!(
        ages("whole", &|_| {}),
        [Some(30), Some(70), Some(40)],
        "the whole journal proves all three"
    );
    let trimmed = ages("trimmed", &|pin| rewrite(pin, &|rows| rows[1..].concat()));
    assert_eq!(
        trimmed,
        [Some(30), None, Some(40)],
        "the opening of R1 is gone"
    );
    let empty = ages("empty", &|pin| rewrite(pin, &|_| String::new()));
    assert_eq!(empty, [None; 3], "no journal proves nothing");
    let [_, running, waiting] = ages("damaged", &|pin| {
        rewrite(pin, &|rows| [rows[0], "{\n", rows[2]].concat());
    });
    assert_eq!(
        [running, waiting],
        [None; 2],
        "a row that cannot be read may hold a change"
    );
    let unexplained = ages("unexplained", &|pin| {
        pin.change(NOW - HOUR, &["R1 | running again"], &[]);
        rewrite(pin, &|rows| rows[..3].concat());
    });
    assert_eq!(unexplained, [None; 3], "the board changed without its row");
}

/// Item 2: "the pin may change at most once an hour because of an age". The three ages turn at
/// three different minutes, and the bridge restarts once. Wrong implementations caught: two edits
/// in one pass, an edit for each line, a limit that a restart forgets, and a pin that stands still
/// for longer than its hour: at every minute each age is the true one or one hour behind it.
#[test]
fn phoneboard_ages_change_the_pin_at_most_once_an_hour() {
    let lines = [
        ("R1", "R1 | running", NOW - 70 * HOUR),
        ("R2", "R2 | running too", NOW - 40 * HOUR - 20 * MINUTE),
        ("W1", "W1 | waiting", NOW - 30 * HOUR - 40 * MINUTE),
    ];
    let mut pin = Pinned::new("hourly");
    for (_, line, at) in lines {
        pin.change(at, &[line], &[]);
    }
    // The minute of each text the pin got, once for each text.
    let mut changed = Vec::new();
    for minute in 0..=180 {
        if minute == 95 {
            pin.restart();
        }
        let now = NOW + minute * MINUTE;
        let before = pin.texts().len();
        pin.pass(now);
        changed.extend(std::iter::repeat_n(minute, pin.texts().len() - before));
        for (id, _, at) in lines {
            let whole = (now - at) / HOUR;
            let age = pin.age(id);
            assert!(
                age == Some(whole) || age == Some(whole - 1),
                "minute {minute}: {id} stands for {whole} h and tells {age:?}"
            );
        }
    }
    assert!(
        changed.windows(2).all(|pair| pair[1] - pair[0] >= 60),
        "minutes at which the pin changed: {changed:?}"
    );
}

/// The bridge passes every two seconds and reads the fleet at most once a minute, so an age may
/// not cost a whole journal on each pass (the ruling of #233). Green before the code as well.
#[test]
fn phoneboard_an_unchanged_journal_is_not_parsed_on_every_pass() {
    let mut pin = Pinned::new("cost");
    pin.change(NOW - 70 * HOUR, &["R1 | running"], &[]);
    pin.pass(NOW);
    let journal = fs::metadata(pin.journal()).expect("the journal").len();
    let before = crate::events::parsed_bytes();
    for pass in 1..=20 {
        pin.pass(NOW + 2 * pass);
    }
    let parsed = crate::events::parsed_bytes() - before;
    assert!(
        parsed <= journal,
        "20 passes in 40 seconds parsed {parsed} bytes of a journal of {journal}"
    );
}

/// Item 3. Wrong implementations caught: a label cut inside an entity, a link that opens its
/// short form, and a path that the phone cannot open.
#[test]
fn phoneboard_a_long_link_gets_a_short_name_and_a_path_says_file_in_the_pin() {
    let long = format!(
        "https://example.test/team/project/pull/12?{}",
        "view=a&row=b&".repeat(18)
    );
    let mut pin = Pinned::new("links");
    let choose = format!("D1 | choose | {long}");
    let running = "R1 | running | /srv/notes/private plan/report.html";
    pin.change(NOW - HOUR, &[&choose, running], &[]);
    pin.pass(NOW);

    let shown = pin.last();
    let links = shown.links.as_deref().expect("the pin is HTML");
    let [link] = links else {
        panic!("one link: {links:?}");
    };
    assert_eq!(link.target, long, "the name opens the whole link");
    let width = link.label.trim().chars().count();
    assert!((1..=SHORT).contains(&width), "a short name: {link:?}");
    assert!(shown.text.contains("file"), "{}", shown.text);
    for part in ["/srv/notes", "private plan", "report.html"] {
        assert!(!shown.text.contains(part), "{part}: {}", shown.text);
    }
}

// ─── the commands the phone names ────────────────────────────────────────

fn route(text: &str, reply_to: Option<&str>) -> Route {
    let message = Inbound { text, reply_to };
    routing::decide(message, &[], &Sticky::Unset, &Seat::Vacant, NOW)
}

fn refuses(text: &str) -> bool {
    matches!(
        route(text, None),
        Route::Answer(said) | Route::Refused { notice: said, .. } if said.starts_with("Unknown command")
    )
}

/// The slash commands `text` names.
fn commands(text: &str) -> BTreeSet<String> {
    text.split(|found: char| found != '/' && !found.is_ascii_lowercase())
        .filter(|word| word.len() > 1 && word.starts_with('/') && !word[1..].contains('/'))
        .map(str::to_owned)
        .collect()
}

/// The invariant: the phone never names a command that it refuses.
#[test]
fn phoneboard_the_phone_names_no_command_that_it_refuses() {
    assert!(refuses("/nosuch"), "the check sees a refusal");
    let mut pin = Pinned::new("named");
    let crowded: Vec<String> = (1..=12)
        .map(|number| format!("D{number} | {}", "&".repeat(160)))
        .collect();
    let crowded: Vec<&str> = crowded.iter().map(String::as_str).collect();
    pin.change(NOW - HOUR, &crowded, &[]);
    pin.pass(NOW);
    let text = pin.last().text;
    let hint = commands(&text);
    assert!(!hint.is_empty(), "a crowded pin names the way out: {text}");

    let mut named = commands(routing::HELP);
    named.extend(commands(routing::RECOVERY_HINT));
    named.extend(MENU.iter().map(|(command, _)| format!("/{command}")));
    named.extend(hint);
    for command in named {
        assert!(
            !refuses(&command),
            "the phone names {command} and refuses it"
        );
    }
}

/// Item 1: `/board` stands in the help and in the command menu.
#[test]
fn phoneboard_the_help_and_the_menu_offer_the_board() {
    assert!(commands(routing::HELP).contains("/board"));
    assert!(routing::HELP.contains("/board backlog"));
    assert!(MENU.iter().any(|(command, _)| *command == "board"));
}

#[test]
fn phoneboard_board_is_one_command_in_every_spelling() {
    let (board, parked) = (route("/board", None), route("/board backlog", None));
    assert!(!refuses("/board") && !refuses("/board backlog"));
    assert_ne!(board, parked);
    for (text, want) in [
        ("/board@ae_bot", &board),
        ("  /board \n", &board),
        ("/board@ae_bot backlog", &parked),
        ("/board  backlog ", &parked),
    ] {
        for reply_to in [None, Some("[work] lead\nsaid"), Some("")] {
            assert_eq!(&route(text, reply_to), want, "{text:?} to {reply_to:?}");
        }
    }
    assert!(refuses("/boards") && refuses("/boardx backlog"));
}

// ─── `/board` through the real bridge ────────────────────────────────────

/// Ends both bridge threads when dropped, so a failed assertion leaves none.
struct Halt<'a>(&'a AtomicBool);

impl Drop for Halt<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `sent`, each a sender and a text, reaches the bridge as one Telegram batch. The posts the
/// phone gets until `done`, or until the bridge refuses a command. The board is pinned already,
/// so its pass sends no message.
fn ask_phone(
    fixture: &Fixture,
    sent: &[(&str, &str)],
    done: &dyn Fn(&[Shown]) -> bool,
) -> Vec<Shown> {
    let paths = Paths::under(&fixture.root);
    let _ = fs::remove_dir_all(paths.state());
    fs::create_dir_all(paths.state()).expect("the bridge state");
    let pinned = format!("ae-desk-pin 1\nchat {CHAT}\nmessage 7\npinned 1\n");
    fs::write(paths.state().join("desk-pin"), pinned).expect("a pin that stands");
    let date = Timestamp::now().epoch();
    let batch: Vec<String> = (1..)
        .zip(sent)
        .map(|(id, (from, text))| {
            format!(
                r#"{{"update_id":{id},"message":{{"text":"{text}","date":{date},"from":{{"id":{from}}},"chat":{{"id":{CHAT},"type":"private"}}}}}}"#
            )
        })
        .collect();
    let updates = Arc::new(Mutex::new(VecDeque::from([batch.join(",")])));
    let fake = Fake::start(vec![Reply::Phone(updates)]);
    let api = Arc::new(fake.api());
    let relay = Relay::new(
        i64::MIN,
        paths.config.clone(),
        Scope::default(),
        crate::settings_menu::role_holder,
    );
    let knobs = Knobs {
        outbound_interval: Duration::from_millis(50),
        ..Knobs::default()
    };
    let policy = Policy::new(CHAT, vec![OWNER.to_owned()]);
    let stop = Arc::new(AtomicBool::new(false));
    let (words, inbox) = std::sync::mpsc::channel();
    let poller = spawn_inbound(
        Arc::clone(&api),
        policy,
        &paths,
        knobs,
        &relay,
        words,
        Arc::clone(&stop),
    );
    let posts = std::thread::scope(|scope| {
        let halt = Halt(&stop);
        let (api, paths, relay, stop) = (&*api, &paths, &relay, &*stop);
        let pumping = scope.spawn(move || {
            let mut err = Vec::new();
            pump(api, paths, knobs, relay, Some(&inbox), stop, &mut err)
        });
        let until = Instant::now() + PATIENCE;
        loop {
            let posts = shown(&fake, &["/sendMessage"]);
            if done(&posts) || posts.iter().any(Shown::refused) || Instant::now() > until {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // A second copy of an answer would follow at once.
        std::thread::sleep(Duration::from_millis(500));
        drop(halt);
        let outcome = pumping.join().expect("the pump ends");
        assert_eq!(outcome.expect("the pump runs"), 0);
        shown(&fake, &["/sendMessage"])
    });
    poller.join().expect("the poller ends");
    posts
}

/// A running session `name` with the seats `extra` beside its lead pair, and no board.
fn session(fixture: &Fixture, name: &str, id: &str, role: bool, extra: &[String]) -> PathBuf {
    let dir = fixture.root.join("sessions").join(name);
    fixture.start(name);
    fixture.record(&dir, id, "s", role, "replaced");
    fs::remove_file(dir.join(desk::RECORD_FILE)).expect("the board of the fixture");
    let home = fixture.root.to_str().expect("a UTF-8 fixture path");
    for (key, value) in [("AE_SESSION", name), ("AE_HOME", home)] {
        let set = Op::SetEnv {
            session: name,
            key,
            value,
        };
        let (ok, output) = run_tmux_op(&argv(&fixture.server, &set));
        assert!(ok, "{output}");
    }
    let launched = Timestamp::now().epoch() - 1200;
    fs::write(dir.join(".launch-attempt"), launched.to_string()).expect("the launch attempt");
    let mut meta = fs::read_to_string(dir.join("meta")).expect("the meta of the fixture");
    for (slot, seat) in extra.iter().enumerate() {
        writeln!(meta, "seat.spawned.{slot}={seat}").expect("a roster row");
    }
    fs::write(dir.join("meta"), meta).expect("the meta");
    dir
}

/// Each seat of `reasons` declares itself blocked, with its reason.
fn declare(dir: &Path, reasons: &[(String, String)]) {
    let path = dir.join(crate::store::EVENTS);
    let mut journal = fs::read_to_string(&path).unwrap_or_default();
    let at = Timestamp::from_epoch(Timestamp::now().epoch() - 100);
    for (seat, reason) in reasons {
        writeln!(
            journal,
            r#"{{"ts":"{at}","actor":"{seat}","action":"state","ref":"blocked","summary":"{reason}"}}"#
        )
        .expect("a journal row");
    }
    fs::write(path, journal).expect("the journal");
}

/// Item 1. Wrong implementations caught: an answer cut at the limit, an item or a row that two
/// messages repeat or neither shows, an item or a row split between two messages, a link or a
/// reason at the wrong place, a row of a session that the pin may not show, a parked item on the
/// board, and any write to the records.
#[test]
fn phoneboard_board_sends_every_item_and_every_live_row_once() {
    let fixture = Fixture::new();
    let reasons: Vec<(String, String)> = (0..30)
        .map(|n| {
            (
                format!("seat-{n:02}"),
                format!("reason-{n:02} {}", "w".repeat(60)),
            )
        })
        .collect();
    let names: Vec<String> = reasons.iter().map(|(seat, _)| seat.clone()).collect();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &names);
    let other = session(&fixture, ORDINARY, ORDINARY_ID, false, &[]);
    declare(&other, &[("lead".to_owned(), "private-reason".to_owned())]);

    let ids: Vec<String> = [("D", 4), ("C", 4), ("R", 4), ("W", 3), ("L", 1)]
        .iter()
        .flat_map(|(letter, count)| (1..=*count).map(move |number| format!("{letter}{number}")))
        .collect();
    let items: Vec<(String, String)> = ids
        .iter()
        .map(|id| {
            (
                format!("item-{id} <b> & \"{}\"", "y".repeat(110)),
                format!("https://example.test/{id}/pull?a=1&b={}", "z".repeat(40)),
            )
        })
        .collect();
    let lines: Vec<String> = ids
        .iter()
        .zip(&items)
        .map(|(id, (text, link))| format!("{id} | {text} | {link}"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let now = Timestamp::now().epoch();
    set_board(&seat, now - HOUR, &lines);
    set_backlog(&seat, now - HOUR, &["B1 | parked-item".to_owned()]);
    declare(&seat, &reasons);
    let records = [
        desk::RECORD_FILE,
        backlog::RECORD_FILE,
        "meta",
        crate::store::EVENTS,
    ];
    let bytes = || records.map(|file| fs::read(seat.join(file)).expect("a record of the seat"));
    let before = bytes();

    let posts = ask_phone(&fixture, &[(OWNER, "/board")], &|posts| {
        let text = joined(posts);
        items.iter().all(|(item, _)| text.contains(item))
            && reasons.iter().all(|(_, reason)| text.contains(reason))
    });
    let text = joined(&posts);
    assert!(!posts.iter().any(Shown::refused), "{text}");
    assert_each_item_keeps_its_link(&posts, &items);
    for (name, reason) in &reasons {
        let count = (text.matches(name).count(), text.matches(reason).count());
        assert_eq!(count, (1, 1), "the live row of {name}: {text}");
        let row = text.lines().find(|line| line.contains(name));
        assert!(
            row.is_some_and(|row| row.contains(reason)),
            "{name} has its own reason: {row:?}"
        );
    }
    for hidden in ["private-reason", "parked-item"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    assert_eq!(bytes(), before, "`/board` is read only");
}

/// Item 2 in `/board`. Wrong implementations caught: one age for each line, an age of a line that
/// changed two hours ago, a reset of a decision, and an age that no journal proves.
#[test]
fn phoneboard_board_tells_an_age_only_with_its_proof() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    // From the start of the present clock hour: whole hours by the clock and by the count.
    let hour = Timestamp::now().epoch() / HOUR * HOUR;
    let old = [
        "D1 | item-choose",
        "C1 | item-coming",
        "R1 | item-running",
        "R2 | item-young",
        "W1 | item-waiting",
    ];
    set_board(&seat, hour - 70 * HOUR, &old);
    let [choose, _, running, _, waiting] = old;
    let (coming, young) = ("C1 | item-coming later", "R2 | item-young again");
    let later = [choose, coming, running, "R2 | item-young", waiting];
    set_board(&seat, hour - 30 * HOUR, &later);
    let last = [choose, coming, running, young, waiting];
    set_board(&seat, hour - 2 * HOUR, &last);

    let items = [
        ("item-coming later", Some(30)),
        ("item-running", Some(70)),
        ("item-young again", None),
        ("item-waiting", Some(70)),
    ];
    let ask = || {
        let posts = ask_phone(&fixture, &[(OWNER, "/board")], &|posts| !posts.is_empty());
        let text = joined(&posts);
        assert!(!posts.iter().any(Shown::refused), "{text}");
        text
    };
    let text = ask();
    assert!(text.contains("item-choose · waits 2 days"), "{text}");
    for (item, want) in items {
        let age = age_of(&text, item);
        // One hour more only when the clock hour turned during the test.
        let turned = want.map(|hours| hours + 1);
        assert!(age == want || age == turned, "{item} tells {age:?}: {text}");
    }
    fs::remove_file(seat.join(crate::store::EVENTS)).expect("the journal");
    let text = ask();
    assert_eq!(age_of(&text, "item-choose"), None, "{text}");
    for (item, _) in items {
        assert_eq!(age_of(&text, item), None, "no journal, no age: {text}");
    }
}

/// Item 1: `/board backlog` lists the parked items, also when they need several messages.
#[test]
fn phoneboard_backlog_sends_every_parked_item_once_and_no_board_item() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let items: Vec<(String, String)> = (1..=30)
        .map(|number| {
            (
                format!("parked-{number:02} <i> & {}", "x".repeat(130)),
                format!("https://example.test/parked/{number:02}/"),
            )
        })
        .collect();
    let lines: Vec<String> = (1..)
        .zip(&items)
        .map(|(number, (text, link))| format!("B{number} | {text} | {link}"))
        .collect();
    let now = Timestamp::now().epoch();
    set_board(&seat, now - HOUR, &["R1 | board-item"]);
    set_backlog(&seat, now - HOUR, &lines);

    let posts = ask_phone(&fixture, &[(OWNER, "/board backlog")], &|posts| {
        let text = joined(posts);
        items.iter().all(|(item, _)| text.contains(item))
    });
    let text = joined(&posts);
    assert!(!posts.iter().any(Shown::refused), "{text}");
    assert_each_item_keeps_its_link(&posts, &items);
    assert!(!text.contains("board-item"), "{text}");
}

/// Item 1 for the owner alone. A stranger asks in the same batch for the other list, so an answer
/// to the stranger shows, also when it is the only one. A small list is one message.
#[test]
fn phoneboard_a_stranger_gets_no_board_and_no_backlog() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let now = Timestamp::now().epoch();
    set_board(&seat, now - HOUR, &["R1 | board-item"]);
    set_backlog(&seat, now - HOUR, &["B1 | parked-item".to_owned()]);
    for (theirs, ours, want, never) in [
        ("/board", "/board backlog", "parked-item", "board-item"),
        ("/board backlog", "/board", "board-item", "parked-item"),
    ] {
        let asks = [(STRANGER, theirs), (OWNER, ours)];
        let posts = ask_phone(&fixture, &asks, &|posts| joined(posts).contains(want));
        let text = joined(&posts);
        assert_eq!(posts.len(), 1, "one answer to {ours}: {text}");
        assert!(text.contains(want), "the owner asked {ours}: {text}");
        assert!(!text.contains(never), "a stranger asked {theirs}: {text}");
    }
}

/// Item 1 and the invariant: an absent seat, an absent record and a damaged record are each
/// answered, once, and a damaged record does not read as an absent one.
#[test]
fn phoneboard_board_answers_without_a_seat_and_with_an_absent_or_damaged_record() {
    let fixture = Fixture::new();
    session(&fixture, ORDINARY, ORDINARY_ID, false, &[]);
    let asks = [(OWNER, "/board"), (OWNER, "/board backlog")];
    let both = |now: &str| {
        let posts = ask_phone(&fixture, &asks, &|posts| posts.len() >= 2);
        assert!(!posts.iter().any(Shown::refused), "{now}: {posts:?}");
        assert_eq!(posts.len(), 2, "{now}, one answer each: {posts:?}");
        posts
    };
    let vacant = both("no seat");
    assert!(vacant.iter().all(|post| !post.text.trim().is_empty()));

    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let absent = both("no record");
    for name in ["board", "backlog"] {
        let named = |post: &Shown| post.text.to_lowercase().contains(name);
        assert!(absent.iter().any(named), "no {name}: {absent:?}");
    }

    for record in [desk::RECORD_FILE, backlog::RECORD_FILE] {
        fs::write(seat.join(record), "broken\n").expect("a damaged record");
    }
    let damaged = both("damaged records");
    let same = |post: &Shown| absent.iter().any(|other| other.text == post.text);
    assert!(
        !damaged.iter().any(same),
        "a damaged record is not an absent one: {damaged:?}"
    );
}

// ─── rulings 8 and 9: a page that Telegram refuses, and scope "all" ──────

/// The id of the update that holds the owner's `/board`.
const UPDATE: i64 = 31;
/// How often the bridge tries one update before it gives up.
const TRIES: u32 = 3;

/// One call of the bridge, in the order in which Telegram gets them.
#[derive(Debug, Clone)]
enum Call {
    /// A poll for the updates from this id on.
    Poll(i64),
    /// A message that the phone shows.
    Taken(String),
    /// A page that Telegram refuses.
    Refused,
}

/// Whether `text` is the notice of a give-up, by the words that each such notice has today.
fn gives_up(text: &str) -> bool {
    text.to_lowercase().contains("giving up")
}

/// The messages of `calls` that the phone shows.
fn taken(calls: &[Call]) -> Vec<&str> {
    let texts = calls.iter().filter_map(|call| match call {
        Call::Taken(text) => Some(text.as_str()),
        Call::Poll(_) | Call::Refused => None,
    });
    texts.collect()
}

/// The marks of the items and of the live rows in `text`, in their order.
fn marks(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|word| word.starts_with("item-") || word.starts_with("reason-"))
        .collect()
}

/// Telegram with one `/board` of the owner, which it sends until a poll asks past it. It refuses
/// a page with the mark `page` for `times` times, and it takes every other message.
fn refusing(page: &str, times: usize, calls: &Arc<Mutex<Vec<Call>>>) -> Reply {
    let date = Timestamp::now().epoch();
    let update = format!(
        r#"{{"update_id":{UPDATE},"message":{{"text":"/board","date":{date},"from":{{"id":{OWNER}}},"chat":{{"id":{CHAT},"type":"private"}}}}}}"#
    );
    let (page, left, calls) = (page.to_owned(), Mutex::new(times), Arc::clone(calls));
    let judge = move |path: &str, body: &str| {
        let body = json::parse(body).expect("a JSON body");
        let log = |call| calls.lock().expect("the calls").push(call);
        if path.ends_with("/getUpdates") {
            let Some(&Value::Num(from)) = body.get("offset") else {
                panic!("a poll names its offset");
            };
            log(Call::Poll(from));
            let owed = if from > UPDATE { "" } else { update.as_str() };
            return Reply::json(200, &format!(r#"{{"ok":true,"result":[{owed}]}}"#));
        }
        if !path.ends_with("/sendMessage") {
            return Reply::ok();
        }
        let text = Shown::of(&body).text;
        let mut left = left.lock().expect("the refusals that are left");
        if *left == 0 || !text.contains(&page) || gives_up(&text) {
            log(Call::Taken(text));
            return Reply::ok();
        }
        *left -= 1;
        log(Call::Refused);
        let refusal = r#"{"ok":false,"error_code":429,"description":"Too Many Requests"}"#;
        Reply::json(429, refusal)
    };
    Reply::Judged(crate::telegram::tests::Judge(Arc::new(judge)))
}

/// The calls of the bridge of `fixture` under the scope `outbound`, until it asks past the
/// owner's `/board` and for a moment after that. [`refusing`] tells `page` and `times`.
fn ask_judged(fixture: &Fixture, outbound: Scope, page: &str, times: usize) -> Vec<Call> {
    let paths = Paths::under(&fixture.root);
    let _ = fs::remove_dir_all(paths.state());
    fs::create_dir_all(paths.state()).expect("the bridge state");
    let pinned = format!("ae-desk-pin 1\nchat {CHAT}\nmessage 7\npinned 1\n");
    fs::write(paths.state().join("desk-pin"), pinned).expect("a pin that stands");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let fake = Fake::start(vec![refusing(page, times, &calls)]);
    let api = Arc::new(fake.api());
    let census = crate::settings_menu::role_holder;
    let relay = Relay::new(i64::MIN, paths.config.clone(), outbound, census);
    let knobs = Knobs {
        inbound: crate::telegram::inbound::Knobs {
            retry_max: TRIES,
            hard_retry_max: TRIES,
            ..crate::telegram::inbound::Knobs::default()
        },
        outbound_interval: Duration::from_millis(50),
        ..Knobs::default()
    };
    let policy = Policy::new(CHAT, vec![OWNER.to_owned()]);
    let stop = Arc::new(AtomicBool::new(false));
    let (words, inbox) = std::sync::mpsc::channel();
    let poller = spawn_inbound(
        Arc::clone(&api),
        policy,
        &paths,
        knobs,
        &relay,
        words,
        Arc::clone(&stop),
    );
    let seen = || calls.lock().expect("the calls").clone();
    std::thread::scope(|scope| {
        let halt = Halt(&stop);
        let (api, paths, relay, stop) = (&*api, &paths, &relay, &*stop);
        let pumping = scope.spawn(move || {
            let mut err = Vec::new();
            pump(api, paths, knobs, relay, Some(&inbox), stop, &mut err)
        });
        let until = Instant::now() + PATIENCE;
        let past = |call: &Call| matches!(call, Call::Poll(from) if *from > UPDATE);
        while !seen().iter().any(past) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        // A second copy of a page or of a notice would follow at once.
        std::thread::sleep(Duration::from_millis(500));
        drop(halt);
        let outcome = pumping.join().expect("the pump ends");
        assert_eq!(outcome.expect("the pump runs"), 0);
    });
    poller.join().expect("the poller ends");
    seen()
}

/// Every poll before `calls[at]` asks for the same updates, and a poll after it asks past the
/// owner's update.
fn assert_the_offset_moves_after(calls: &[Call], at: usize) {
    let polls = |calls: &[Call]| -> Vec<i64> {
        let asked = calls.iter().filter_map(|call| match call {
            Call::Poll(from) => Some(*from),
            Call::Taken(_) | Call::Refused => None,
        });
        asked.collect()
    };
    let (before, after) = (polls(&calls[..at]), polls(&calls[at..]));
    let first = before.first().expect("a poll brings the command");
    let stays = before.iter().all(|from| from == first);
    assert!(stays, "the offset stays: {before:?}");
    let moves = after.contains(&(UPDATE + 1));
    assert!(moves, "the offset moves after that: {after:?}");
}

/// Rulings 8 (b) and 9. Earlier pages may come again, so the cell does not count them. Wrong
/// implementations caught: a refused page that nobody sends again, a later page that is lost or
/// comes out of order, an offset that moves before the last page or before the notice, and a
/// give-up without a notice, with two, or with one that does not name the page.
#[test]
fn phoneboard_a_refused_page_holds_the_offset_until_it_arrives_or_is_named() {
    let fixture = Fixture::new();
    let reasons: Vec<(String, String)> = (0..120)
        .map(|n| {
            let reason = format!("reason-{n:03} {}", "w".repeat(80));
            (format!("seat-{n:03}"), reason)
        })
        .collect();
    let names: Vec<String> = reasons.iter().map(|(seat, _)| seat.clone()).collect();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &names);
    let board = ["C1 | item-001", "R1 | item-002"];
    set_board(&seat, Timestamp::now().epoch() - HOUR, &board);
    declare(&seat, &reasons);

    // The answer without a refusal tells the pages and their order.
    let calls = ask_judged(&fixture, Scope::default(), "", 0);
    let pages = taken(&calls);
    let text = pages.join("\n");
    assert!(!text.contains("Unknown command"), "{text}");
    let order = marks(&text);
    let once: BTreeSet<&str> = order.iter().copied().collect();
    assert_eq!((order.len(), once.len()), (122, 122), "{text}");
    assert!(pages.len() > 2, "a page follows the second: {text}");
    let second = marks(pages[1])[0];
    let start = order.iter().position(|mark| *mark == second);
    let rest = &order[start.expect("the second page is in the answer")..];

    // One refusal: the page and every later page come on a later poll, then the offset moves.
    let calls = ask_judged(&fixture, Scope::default(), second, 1);
    let refused = calls.iter().position(|call| matches!(call, Call::Refused));
    let refused = refused.expect("Telegram refuses the page");
    let before = taken(&calls[..refused]);
    assert_eq!(before.len(), 1, "the second page is refused: {before:?}");
    let comes = |call: &Call| matches!(call, Call::Taken(text) if text.contains(second));
    let again = calls.iter().position(comes);
    let again = again.expect("the refused page comes again");
    let between = &calls[refused..again];
    let polled = between.iter().any(|call| matches!(call, Call::Poll(_)));
    assert!(polled, "it comes on a later poll: {between:?}");
    let came = taken(&calls[again..]).into_iter().flat_map(marks);
    let came: Vec<&str> = came.skip_while(|mark| *mark != second).collect();
    assert_eq!(
        came, rest,
        "the refused page and every later page, in order"
    );
    let last = calls
        .iter()
        .rposition(|call| matches!(call, Call::Taken(_)));
    assert_the_offset_moves_after(&calls, last.expect("the last page"));

    // Refused every time: one notice at the bound names the page, then the offset moves.
    let calls = ask_judged(&fixture, Scope::default(), second, usize::MAX);
    let mut notices = taken(&calls);
    notices.retain(|text| gives_up(text));
    assert_eq!(notices.len(), 1, "one notice: {notices:?}");
    let mut numbers = notices[0].split(|c: char| !c.is_ascii_digit());
    let tells = notices[0].to_lowercase().contains("page") && numbers.any(|number| number == "2");
    assert!(tells, "the notice names page 2: {notices:?}");
    let told = |call: &Call| matches!(call, Call::Taken(text) if gives_up(text));
    let told = calls.iter().position(told);
    assert_the_offset_moves_after(&calls, told.expect("the notice"));
}

/// Ruling 8 (c). Wrong implementations caught: an answer without a board because this scope names
/// no session, and the board of another session.
#[test]
fn phoneboard_board_under_scope_all_is_the_board_of_the_orchestrator() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let other = session(&fixture, ORDINARY, ORDINARY_ID, false, &[]);
    let at = Timestamp::now().epoch() - HOUR;
    set_board(&seat, at, &["R1 | item-of-the-orchestrator"]);
    set_board(&other, at, &["R1 | item-of-another-session"]);
    let outbound = Scope {
        mode: crate::telegram::scope::Mode::All,
        also: Vec::new(),
    };
    let calls = ask_judged(&fixture, outbound, "", 0);
    let text = taken(&calls).join("\n");
    assert!(!text.contains("Unknown command"), "{text}");
    let count = text.matches("item-of-the-orchestrator").count();
    assert_eq!(count, 1, "{text}");
    assert!(!text.contains("item-of-another-session"), "{text}");
}

#[test]
fn phonewait201_the_live_ask_dates_from_the_request() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    set_board(&seat, Timestamp::now().epoch() - 70, &["R1 | Work"]);
    let request = Timestamp::from_epoch(Timestamp::now().epoch() - 3 * HOUR - 300);
    let row = format!(
        r#"{{"ts":"{request}","actor":"lead","action":"ask","target":"console:local","ref":"ae-20261124T100000Z-0000abcd","summary":"Please confirm"}}"#
    );
    crate::store::open(&seat)
        .append_event(&format!("{row}\n"))
        .expect("the owner ask");
    let posts = ask_phone(&fixture, &[(OWNER, "/board")], &|posts| !posts.is_empty());
    let page = joined(&posts);
    let ask = page
        .lines()
        .find(|line| line.contains("ask ae-20261124T100000Z-0000abcd from"));
    assert!(ask.is_some_and(|line| line.contains("waits 3 h")), "{page}");
}
