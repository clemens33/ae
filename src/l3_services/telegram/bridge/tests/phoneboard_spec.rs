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

/// One message as the phone shows it.
#[derive(Debug)]
struct Shown {
    /// The text without its markup.
    text: String,
    /// Each link of an HTML message: what it opens and its label. `None` for plain text.
    links: Option<Vec<(String, String)>>,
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
        let mut open: Vec<(&str, String, usize)> = Vec::new();
        let mut rest = raw;
        while let Some(at) = rest.find('<') {
            text.push_str(&unescape(&rest[..at]));
            let (tag, after) = rest[at + 1..].split_once('>').expect("a tag closes");
            rest = after;
            if let Some(name) = tag.strip_prefix('/') {
                let (opened, href, from) = open.pop().expect("a tag that is open");
                assert_eq!(opened, name, "the tags nest: {raw}");
                if opened == "a" {
                    links.push((href, text[from..].to_owned()));
                }
            } else {
                let name = tag.split(' ').next().unwrap_or_default();
                let known = ["a", "b", "strong", "i", "em", "u", "s", "code", "pre"];
                assert!(known.contains(&name), "Telegram knows no <{tag}>: {raw}");
                let href = tag
                    .strip_prefix("a href=\"")
                    .and_then(|href| href.strip_suffix('"'))
                    .map(unescape)
                    .unwrap_or_default();
                open.push((name, href, text.len()));
            }
        }
        text.push_str(&unescape(rest));
        assert!(open.is_empty(), "every tag closes: {raw}");
        Self {
            text,
            links: Some(links),
        }
    }

    /// How often this message opens `link`.
    fn opens(&self, link: &str) -> usize {
        self.links.as_ref().map_or_else(
            || self.text.matches(link).count(),
            |links| links.iter().filter(|(href, _)| href == link).count(),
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
        .collect()
}

fn joined(posts: &[Shown]) -> String {
    let texts: Vec<&str> = posts.iter().map(|post| post.text.as_str()).collect();
    texts.join("\n")
}

/// The whole hours that the first line with `mark` ends with, or `None` when it tells no age.
fn age_of(text: &str, mark: &str) -> Option<i64> {
    let line = text
        .lines()
        .find(|line| line.contains(mark))
        .unwrap_or_else(|| panic!("no line with {mark}: {text}"));
    let (_, age) = line.rsplit_once("unchanged ")?;
    let hours = age.strip_suffix(" h").and_then(|hours| hours.parse().ok());
    Some(hours.unwrap_or_else(|| panic!("the line does not end with whole hours: {line}")))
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

    let text = pin.last().text;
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
        assert_eq!(age_of(&text, id), age, "{id}: {text}");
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
        let text = pin.last().text;
        ["C1", "R1", "W1"].map(|id| age_of(&text, id))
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
/// three different minutes, and the bridge restarts once. The age must still move.
#[test]
fn phoneboard_ages_change_the_pin_at_most_once_an_hour() {
    let mut pin = Pinned::new("hourly");
    pin.change(NOW - 70 * HOUR, &["R1 | running"], &[]);
    pin.change(NOW - 40 * HOUR - 20 * MINUTE, &["R2 | running too"], &[]);
    pin.change(NOW - 30 * HOUR - 40 * MINUTE, &["W1 | waiting"], &[]);
    let mut changed = Vec::new();
    for minute in 0..=180 {
        if minute == 95 {
            pin.restart();
        }
        let before = pin.texts().len();
        pin.pass(NOW + minute * MINUTE);
        if pin.texts().len() > before {
            changed.push(minute);
        }
    }
    let age = age_of(&pin.last().text, "R1");
    assert!(matches!(age, Some(72 | 73)), "three hours later: {age:?}");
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
    let [(opens, name)] = links else {
        panic!("one link: {links:?}");
    };
    assert_eq!(opens, &long, "the name opens the whole link");
    let width = name.trim().chars().count();
    assert!((1..=SHORT).contains(&width), "a short name: {name:?}");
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
    matches!(route(text, None), Route::Answer(said) if said.starts_with("Unknown command"))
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
/// messages repeat or neither shows, an item split between two messages, a row of a session that
/// the pin may not show, a parked item on the board, and any write to the records.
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
    let text_of = |id: &str| format!("item-{id} <b> & \"{}\"", "y".repeat(110));
    let link_of = |id: &str| format!("https://example.test/{id}/pull?a=1&b={}", "z".repeat(40));
    let lines: Vec<String> = ids
        .iter()
        .map(|id| format!("{id} | {} | {}", text_of(id), link_of(id)))
        .collect();
    // 70 whole hours before the present clock hour: 70 by the clock and by the count.
    let hour = Timestamp::now().epoch() / HOUR * HOUR;
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    set_board(&seat, hour - 70 * HOUR, &lines);
    set_backlog(&seat, hour - 60 * HOUR, &["B1 | parked-item".to_owned()]);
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
        ids.iter().all(|id| text.contains(&text_of(id)))
            && reasons.iter().all(|(_, reason)| text.contains(reason))
    });
    let text = joined(&posts);
    assert!(!posts.iter().any(Shown::refused), "{text}");
    for post in &posts {
        let units = post.text.encode_utf16().count();
        assert!(units <= LIMIT, "one message has {units} units");
    }
    for id in &ids {
        let whole = text.matches(&text_of(id)).count();
        let opened: usize = posts.iter().map(|post| post.opens(&link_of(id))).sum();
        assert_eq!((whole, opened), (1, 1), "{id} and its link: {text}");
    }
    for (name, reason) in &reasons {
        let rows = (text.matches(name).count(), text.matches(reason).count());
        assert_eq!(rows, (1, 1), "the live row of {name}: {text}");
    }
    for hidden in ["private-reason", "parked-item"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    // 71 only when the clock hour turned during the test.
    let age = age_of(&text, &text_of("R1"));
    assert!(matches!(age, Some(70 | 71)), "{age:?}: {text}");
    assert_eq!(age_of(&text, &text_of("D1")), None, "{text}");
    assert_eq!(bytes(), before, "`/board` is read only");
}

/// Item 1: `/board backlog` lists the parked items, also when they need several messages.
#[test]
fn phoneboard_backlog_sends_every_parked_item_once_and_no_board_item() {
    let fixture = Fixture::new();
    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let text_of = |number: usize| format!("parked-{number:02} <i> & {}", "x".repeat(130));
    let link_of = |number: usize| format!("https://example.test/parked/{number:02}/");
    let lines: Vec<String> = (1..=30)
        .map(|number| format!("B{number} | {} | {}", text_of(number), link_of(number)))
        .collect();
    let now = Timestamp::now().epoch();
    set_board(&seat, now - HOUR, &["R1 | board-item"]);
    set_backlog(&seat, now - HOUR, &lines);

    let posts = ask_phone(&fixture, &[(OWNER, "/board backlog")], &|posts| {
        let text = joined(posts);
        (1..=30).all(|number| text.contains(&text_of(number)))
    });
    let text = joined(&posts);
    assert!(!posts.iter().any(Shown::refused), "{text}");
    for post in &posts {
        let units = post.text.encode_utf16().count();
        assert!(units <= LIMIT, "one message has {units} units");
    }
    for number in 1..=30 {
        let whole = text.matches(&text_of(number)).count();
        let link = link_of(number);
        let opened: usize = posts.iter().map(|post| post.opens(&link)).sum();
        assert_eq!((whole, opened), (1, 1), "B{number} and its link: {text}");
    }
    assert!(!text.contains("board-item"), "{text}");
}

/// Item 1 and the invariant: a small board is one message, an absent record, a damaged record and
/// an absent seat are each answered, and a stranger gets nothing.
#[test]
fn phoneboard_board_answers_a_small_an_absent_and_a_damaged_board() {
    let fixture = Fixture::new();
    session(&fixture, ORDINARY, ORDINARY_ID, false, &[]);
    let asks = [(STRANGER, "/board"), (OWNER, "/board")];
    let vacant = ask_phone(&fixture, &asks, &|posts| !posts.is_empty());
    assert_eq!(vacant.len(), 1, "the owner alone is answered: {vacant:?}");
    assert!(!vacant[0].refused(), "no seat: {vacant:?}");
    assert!(!vacant[0].text.trim().is_empty());

    let seat = session(&fixture, SEAT, SEAT_ID, true, &[]);
    let asks = [(OWNER, "/board"), (OWNER, "/board backlog")];
    let both = || ask_phone(&fixture, &asks, &|posts| posts.len() >= 2);
    let says = |posts: &[Shown], word: &str| {
        let found = |post: &Shown| post.text.to_lowercase().contains(word);
        posts.iter().any(found)
    };
    let absent = both();
    assert_eq!(absent.len(), 2, "one answer each: {absent:?}");
    assert!(!absent.iter().any(Shown::refused), "{absent:?}");
    assert!(says(&absent, "board") && says(&absent, "backlog"));

    for record in [desk::RECORD_FILE, backlog::RECORD_FILE] {
        fs::write(seat.join(record), "broken\n").expect("a damaged record");
    }
    let damaged = both();
    assert_eq!(damaged.len(), 2, "one answer each: {damaged:?}");
    let same = |post: &Shown| absent.iter().any(|other| other.text == post.text);
    assert!(
        !damaged.iter().any(same),
        "a damaged record is not an absent one: {damaged:?}"
    );

    for record in [desk::RECORD_FILE, backlog::RECORD_FILE] {
        fs::remove_file(seat.join(record)).expect("the damaged record");
    }
    let now = Timestamp::now().epoch();
    set_board(&seat, now - HOUR, &["R1 | board-item"]);
    let small = ask_phone(&fixture, &asks[..1], &|posts| !posts.is_empty());
    assert_eq!(small.len(), 1, "a small board needs one message: {small:?}");
    assert!(says(&small, "board-item"), "{small:?}");
}
