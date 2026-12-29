//! FROZEN ACCEPTANCE (boxalert, part B): unsent text in the input box of the lead holds up its
//! messages, and the watchdog tells the owner once.
//!
//! While a leftover draft stands in a box, every delivery to that seat is refused, and only the
//! sender learns it. The ruling:
//!
//! * The watchdog tells the owner once when the box of a local lead or orchestrator seat holds
//!   unsent text over two consecutive cycles and a delivery to that seat was refused for that
//!   reason in this time. The row names the session, the seat and since when, never the text.
//!   Both seats of a lead pair count. A spawned worker does not.
//! * A refusal counts too when it is at most one interval older than the first sight of the text.
//! * "Unsent text" means what it means to the gate that refuses a delivery: a draft of several rows
//!   is one, for each client, and the hint about its own queue that a client draws is none. An open
//!   question of the client is none either, although the gate refuses for it with the same words.
//! * It tells this once for each blockage, and again only after it saw the box free.
//! * A line of `ae chat` that only waits is no refused delivery. The chat itself says why it waits.
//! * While a client gave input on that pane within `VIEW_GRACE`, a person is typing: no alert.
//! * A box that cannot be read gives no alert and no all-clear.
//! * No key is pressed and nothing is cleared.
//!
//! Each world is a private tmux server with a fake client that draws a real input box, the real
//! `send` helper and the real watchdog. The watchdog runs one cycle for each signal of the test
//! (`--step-channel`), so a test counts cycles and never sleeps to wait for one. The fake client
//! logs every byte it reads, so that log proves that only the test pressed keys.
//!
//! An alert is counted by its writer and not by its words: each row in which the watchdog tells
//! the owner something counts. A world starts without such a row, so a premature, a repeated or a
//! reworded alert is seen.
//!
//! What stays open here: no test can tell the start of a blockage from a later minute, because that
//! needs a wait of a minute. A unit test of the product gives the times in and pins the start. A
//! refusal before the last delivery that landed must not count, and no test here lands one.
//!
//! RED on `d96423d98`, which never tells the owner about a box: the fifteen tests that read an
//! alert with `told_once`. GREEN there, as guards on the change: the six `..._tells_nobody` tests.
//! `ae chat` and Telegram (part A) are in `boxalert_chat_spec` and `boxalert_phone_spec`.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures build a private world, read its files and fail on setup errors"
)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ae::events::Event;
use ae::harness_state::has_human_draft;
use ae::time::Timestamp;
use ae::tool::ToolKind;

use super::cli::{OwnedChild, Runner, bounded, tmux_attached_client};
use super::renametell_routing_spec::{A, CEILING, Rig};
use super::support::edit_once;
use super::watchdog_step::Stepper;

const SESSION: &str = "harbour";
const LEAD: &str = "lead";
const COLEAD: &str = "colead";
const KID: &str = "kid";

/// What a person left in the box. The first word stands nowhere else.
const DRAFT: &str = "quokka half a thought";
const SECOND: &str = "quokka another thought";
/// The clients draw this one over three rows.
const LONG: &str = "quokka a thought that goes on for longer than one row of the box can show, and that \
                    nobody has sent, because the person who typed it went to lunch";
const SECRET: &str = "quokka";

/// The frozen words of the alert.
const HOLDS: &str = "holds unsent text";

/// What a chat shows while a line of the owner waits for the box of the lead.
const WAITS: &str = "@lead: queued (0 ahead, waiting: draft)";

/// Why a delivery is refused, as its sender and the journal read it today.
const OCCUPIED: &str = "composer occupied";
const UNREADABLE: &str = "composer unreadable";

/// Input of a client counts as a person at the pane for this many seconds.
const VIEW_GRACE: i64 = 4;

const POLL: Duration = Duration::from_millis(25);

/// The fake client logs each byte it reads. `Ctrl-U` empties its box, `Ctrl-L` draws it again.
const KEYS: &str = r#"    open(my $keys, '>>', "$out.keys") or die; binmode($keys);
    print $keys $ch; close($keys) or die;
    if ($ch eq "\x15") { $buf = ''; draw($buf); next; }
    if ($ch eq "\x0c") { draw($buf); next; }
    $buf .= $ch;
"#;

/// It draws its box as the real client does: between two rules, over a status and a mode row.
const ABOVE: [&str; 2] = [r"fake transcript\r\n", r"fake transcript\r\n$border\r\n"];
const BELOW: [&str; 2] = [
    r"  fake-model ~/x\r\n",
    r"  \xf0\x9f\xa7\xa0 fake-model\r\n  \xe2\x8f\xb5\xe2\x8f\xb5 bypass permissions on\r\n",
];

/// While `<receipt>.screen` stands, it shows that text in the place of its box.
const SCREEN: &str = r#"sub draw {
    my ($text) = @_;
    if (open(my $other, '<:raw', "$out.screen")) { local $/; print "\e[H\e[2J", <$other>; return; }"#;

/// It breaks a draft of more than 60 columns into rows, as the real clients do.
const WRAP: [&str; 2] = [
    r"$text =~ s/[\r\n]/ /g;",
    r"$text =~ s/[\r\n]/ /g;
    $text =~ s/(.{1,60})(?: |\z)/$1\r\n  /g, $text =~ s/\r\n  \z// if length($text) > 60;",
];

/// The box of Codex: no rules, a bold sign of its own, and a blank row over the footer.
const CODEX: [[&str; 2]; 3] = [
    [
        r"$border\r\n\e[1m\xe2\x9d\xaf\e[0m\xc2\xa0$text",
        r"\r\n\e[1m\xe2\x80\xba\e[0m $text",
    ],
    [r"$text\r\n$border\r\n", r"$text\r\n\r\n"],
    [
        r"  \xf0\x9f\xa7\xa0 fake-model\r\n  \xe2\x8f\xb5\xe2\x8f\xb5 bypass permissions on\r\n",
        r"  gpt-5.6-sol high \xc2\xb7 ~/x\r\n",
    ],
];

/// A screen without any box, so nobody can read it.
const BLIND: &str = "fake output\r\nstill working\r\n";

/// A question of Claude Code over a long command, as a live pane showed it on 28 December 2026. The
/// gate refused a message at that pane with "composer occupied", because it takes the rows from the
/// selected answer down for the content of a box.
const DIALOG: &str = " │ --the-end-of-a-long-command\r\n\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n   \
                      2. No\r\n ↑ 35 more lines\r\n tab to amend · ctrl+x r to report unwanted prompt \
                      · esc to cancel\r\n";

fn now() -> i64 {
    Timestamp::now().epoch()
}

/// What `command` did. A command that hangs is ended after `CEILING`.
fn finished(command: &mut Runner) -> Output {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("SETUP: a command of ae");
    bounded(child, CEILING).expect("SETUP: a command of ae that ends")
}

/// A session, seen from the one seat whose box is under test.
struct World {
    rig: Rc<Rig>,
    seat: &'static str,
    /// The pane with the box, and the pane that the deliveries come from.
    pane: String,
    sender: String,
    /// Where the fake client writes what is submitted. Its other files stand beside it.
    receipt: PathBuf,
    /// Every byte the test typed into the box.
    typed: RefCell<String>,
}

impl World {
    /// The box of the lead.
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        let agent = rig.scratch.join("claude");
        let fake = fs::read_to_string(&agent).expect("SETUP: the fake client");
        let fake = edit_once(&fake, "    $buf .= $ch;\n", KEYS);
        let fake = edit_once(&fake, "sub draw {\n    my ($text) = @_;", SCREEN);
        let fake = edit_once(&fake, WRAP[0], WRAP[1]);
        let fake = edit_once(&fake, ABOVE[0], ABOVE[1]);
        let fake = edit_once(&fake, BELOW[0], BELOW[1]);
        fs::write(&agent, fake).expect("SETUP: the fake client with a key log");
        let [pane, sender] = rig.create(SESSION, A);
        let receipt = rig.receipt(A, LEAD);
        Self {
            rig: Rc::new(rig),
            seat: LEAD,
            pane,
            sender,
            receipt,
            typed: RefCell::default(),
        }
    }

    /// The same session with the box of the colead under test. The lead sends to it.
    fn colead(&self) -> Self {
        Self {
            rig: Rc::clone(&self.rig),
            seat: COLEAD,
            pane: self.sender.clone(),
            sender: self.pane.clone(),
            receipt: self.rig.receipt(A, COLEAD),
            typed: RefCell::default(),
        }
    }

    /// The box of the lead in a session whose lead runs Codex.
    fn of_codex(tag: &str) -> Self {
        let world = Self::new(tag);
        let [claude, codex] = ["claude", "codex"].map(|name| world.rig.scratch.join(name));
        let mut fake = fs::read_to_string(claude).expect("SETUP: the fake client");
        for [from, to] in CODEX {
            fake = edit_once(&fake, from, to);
        }
        fs::write(&codex, fake).expect("SETUP: the fake Codex");
        world.edit_meta(|meta| meta.replace("agent_bin.main=claude", "agent_bin.main=codex"));
        let run = format!("exec perl {} {}", codex.display(), world.receipt.display());
        world
            .rig
            .tmux(&["respawn-pane", "-k", "-t", &world.pane, &run]);
        world.until("SETUP: the box of Codex", || {
            world.screen(&world.pane).contains('›')
        });
        world
    }

    /// The box of a spawned worker: the second seat of the session becomes one.
    fn of_a_worker(tag: &str) -> Self {
        let mut world = Self::new(tag).colead();
        world.seat = KID;
        world.edit_meta(|meta| meta.replace("worker.0", "spawned.0").replace(COLEAD, KID));
        for (name, value) in [("@ae_slot", "spawned.0"), ("@ae_agent", KID)] {
            let args = ["set-option", "-p", "-t", &world.pane, name, value];
            world.rig.tmux(&args);
        }
        world
    }

    fn edit_meta(&self, edit: impl Fn(&str) -> String) {
        let meta = self.rig.dir(SESSION).join("meta");
        let text = fs::read_to_string(&meta).expect("SETUP: the meta");
        fs::write(&meta, edit(&text)).expect("SETUP: the edited meta");
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.rig.dir(SESSION).join("events.jsonl")).unwrap_or_default()
    }

    fn events(&self) -> Vec<Event> {
        self.journal()
            .lines()
            .map(|row| Event::parse_line(row).expect("every journal row parses"))
            .collect()
    }

    #[track_caller]
    fn until(&self, what: &str, met: impl Fn() -> bool) {
        let deadline = Instant::now() + CEILING;
        while !met() {
            assert!(Instant::now() < deadline, "{what}: {}", self.journal());
            std::thread::sleep(POLL);
        }
    }

    fn screen(&self, pane: &str) -> String {
        self.rig.tmux(&["capture-pane", "-p", "-t", pane])
    }

    /// The rows of the box, or none while the screen shows no box.
    fn rows(&self) -> Vec<String> {
        let signs = ['❯', '›'];
        self.screen(&self.pane)
            .lines()
            .skip_while(|row| !row.starts_with(signs))
            .take_while(|row| !row.starts_with('─') && !row.is_empty())
            .map(|row| row.trim_start_matches(signs).trim().to_owned())
            .collect()
    }

    /// The text in the box, or `None` while the screen shows no box.
    fn shown(&self) -> Option<String> {
        let rows = self.rows();
        (!rows.is_empty()).then(|| rows.join(" "))
    }

    /// A person presses `keys`, which reach the box as `bytes`.
    fn presses(&self, keys: &[&str], bytes: &str) {
        let mut args = vec!["send-keys", "-t", self.pane.as_str()];
        args.extend_from_slice(keys);
        self.rig.tmux(&args);
        self.typed.borrow_mut().push_str(bytes);
    }

    /// A person leaves `text` in the box, over as many rows as it needs.
    fn leaves(&self, text: &str) {
        self.presses(&["-l", text], text);
        self.until("SETUP: the draft is in the box", || {
            self.shown().as_deref() == Some(text)
        });
    }

    fn types(&self, text: &str) {
        self.leaves(text);
        let screen = self.screen(&self.pane);
        assert!(
            has_human_draft(&screen, ToolKind::Claude),
            "SETUP: the watchdog's present read sees a draft: {screen}"
        );
    }

    fn clears(&self) {
        self.presses(&["C-u"], "\u{15}");
        self.until("SETUP: the box is empty", || {
            self.shown().as_deref() == Some("")
        });
    }

    /// From now on the pane shows `other`, which has the words `sign`. What the box holds stays.
    fn hides_behind(&self, other: &str, sign: &str) {
        fs::write(self.receipt.with_extension("screen"), other).expect("SETUP: hide the box");
        self.presses(&["C-l"], "\u{c}");
        self.until("SETUP: the other screen", || {
            self.screen(&self.pane).contains(sign)
        });
    }

    /// From now on nobody can read the box.
    fn hides(&self) {
        self.hides_behind(BLIND, "still working");
        assert_eq!(self.shown(), None, "SETUP: no box on the screen");
    }

    fn shows(&self, text: &str) {
        fs::remove_file(self.receipt.with_extension("screen")).expect("SETUP: show the box");
        self.presses(&["C-l"], "\u{c}");
        self.until("SETUP: the box is back", || {
            self.shown().as_deref() == Some(text)
        });
    }

    fn refusals(&self, why: &str) -> usize {
        self.events()
            .iter()
            .filter(|row| row.action == "delivery-abandoned")
            .filter_map(|row| row.summary.as_deref())
            .filter(|text| text.starts_with("refused: ") && text.contains(why))
            .count()
    }

    /// A teammate sends to the seat. The delivery is refused with `why`, and no word of the draft
    /// goes back.
    #[track_caller]
    fn refuses_a_message(&self, why: &str) {
        let before = self.refusals(why);
        let at = format!("@{SESSION}");
        let out = finished(
            self.rig
                .command(Some(&self.sender))
                .env("AE_SEND_DEFER_SEC", "1")
                .args([at.as_str(), "send", self.seat, "please look at the build"]),
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.code() == Some(1) && err.contains(why),
            "SETUP: a delivery refused with {why:?}: {err}"
        );
        assert_eq!(self.refusals(why), before + 1, "SETUP: {}", self.journal());
        assert!(!err.contains(SECRET), "the sender reads the draft: {err}");
    }

    /// The owner opens `ae chat` in the session. Returns its pane.
    fn opens_a_chat(&self) -> String {
        let main = ["set-option", "-t", SESSION, "@ae_main_pane", &self.pane];
        self.rig.tmux(&main);
        let out = finished(self.rig.command(Some(&self.pane)).arg("_console"));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "SETUP: the chat opens: {err}");
        let stamps = "#{@ae_console}|#{pane_id}";
        let panes = ["list-panes", "-s", "-t", SESSION, "-F", stamps];
        let chat = self
            .rig
            .tmux(&panes)
            .lines()
            .find_map(|row| row.strip_prefix(A)?.strip_prefix('|').map(str::to_owned))
            .expect("SETUP: the pane of the chat");
        self.until("SETUP: the chat is ready", || {
            self.screen(&chat).contains("to lead>")
        });
        chat
    }

    /// Each row in which the watchdog tells the owner something, whatever its words. The journal of
    /// a new world has none.
    fn told(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter(|row| row.actor == "watchdog" && row.action == "chat" && row.target.is_none())
            .map(|row| row.summary.unwrap_or_default())
            .collect()
    }

    #[track_caller]
    fn told_nobody(&self) {
        let told = self.told();
        assert!(told.is_empty(), "nobody is told: {told:?}");
    }

    /// The one alert so far, which is about this box.
    #[track_caller]
    fn told_once(&self, from: i64) -> String {
        let told = self.told();
        assert_eq!(told.len(), 1, "one alert: {told:?}\n{}", self.journal());
        self.is_named_in(&told[0], from);
        told[0].clone()
    }

    /// The alert `text` names the session, the seat and since when: a time of day in UTC from
    /// `from` until now.
    #[track_caller]
    fn is_named_in(&self, text: &str, from: i64) {
        assert!(text.contains(HOLDS), "it says why: {text}");
        for name in [SESSION, self.seat] {
            let mut words = text.split(|at: char| !at.is_alphanumeric());
            assert!(words.any(|word| word == name), "it names {name}: {text}");
        }
        let (_, since) = text.split_once("since ").expect("it says since when");
        let mut minutes = from / 60..=now() / 60;
        assert!(
            minutes.any(|at| since.contains(&format!("{:02}:{:02}", at / 60 % 24, at % 60))),
            "it says since when, in UTC: {text}"
        );
    }

    /// Only the test pressed keys, nothing was submitted, and the box holds `text`.
    #[track_caller]
    fn is_untouched(&self, text: &str) {
        // The client reads its keys in order, so this one proves that it read all before it.
        self.presses(&["C-l"], "\u{c}");
        let log = self.receipt.with_extension("keys");
        let keys = || fs::read_to_string(&log).unwrap_or_default();
        let typed = self.typed.borrow();
        self.until("the box read its keys", || keys().len() >= typed.len());
        assert_eq!(keys(), *typed, "only the test pressed keys");
        assert!(!self.receipt.exists(), "nothing was submitted");
        self.until("the box is unchanged", || {
            self.shown().as_deref() == Some(text)
        });
        self.keeps_the_draft_secret();
    }

    /// No word of a draft is in the journal, in a stored message or in the watchdog's output.
    #[track_caller]
    fn keeps_the_draft_secret(&self) {
        let dir = self.rig.dir(SESSION);
        let mut files = vec![dir.join("events.jsonl")];
        files.extend(["watch.out", "watch.err"].map(|name| self.rig.scratch.join(name)));
        let stored = fs::read_dir(dir.join("messages")).into_iter().flatten();
        files.extend(stored.map(|entry| entry.expect("a stored message").path()));
        for file in files {
            let text = fs::read(&file).unwrap_or_default();
            let leaks = String::from_utf8_lossy(&text).contains(SECRET);
            assert!(!leaks, "the draft is in {}", file.display());
        }
    }
}

/// The real watchdog of the session. It runs one cycle for each signal of the test.
struct Watch<'a> {
    world: &'a World,
    child: Option<OwnedChild>,
    stepper: Option<Stepper>,
}

impl<'a> Watch<'a> {
    /// Start it and let it finish its first cycle.
    fn start(world: &'a World, channel: &str) -> Self {
        Self::every(world, channel, "1")
    }

    /// The same with an interval of `seconds`. The test still gives the signal for each cycle.
    fn every(world: &'a World, channel: &str, seconds: &str) -> Self {
        let log = |name: &str| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(world.rig.scratch.join(name))
                .expect("SETUP: a log of the watchdog")
        };
        let child = world
            .rig
            .command(None)
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(world.rig.dir(SESSION))
            .args(["--interval", seconds, "--step-channel", channel])
            .args(["--stale-secs", "999999", "--idle-nudge-secs", "0"])
            .args(["--tg-supervise-secs", "0"])
            .env("AE_SEND_DEFER_SEC", "1")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(log("watch.out"))
            .stderr(log("watch.err"))
            .spawn()
            .expect("SETUP: the real watchdog");
        let mut watch = Self {
            world,
            child: Some(child),
            stepper: Some(Stepper::new(&world.rig.socket, channel)),
        };
        watch.stepper().ready();
        watch
    }

    fn stepper(&mut self) -> &mut Stepper {
        self.stepper.as_mut().expect("a watchdog that runs")
    }

    fn cycles(&mut self, count: u64) {
        self.stepper().steps(count);
    }

    /// It is gone, and the session is as it was.
    fn stop(self) {
        drop(self);
    }
}

impl Drop for Watch<'_> {
    /// A watchdog ends at the first cycle that finds no meta. The stepper signals that cycle when
    /// it goes. This runs after a failed assertion too, so nothing here may panic.
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let meta = self.world.rig.dir(SESSION).join("meta");
        let saved = fs::read(&meta);
        let _ = fs::remove_file(&meta);
        drop(self.stepper.take());
        let _ = bounded(child, CEILING);
        if let Ok(saved) = saved {
            let _ = fs::write(&meta, saved);
        }
    }
}

/// A person who types at the terminal. Attaching counts as input of a client on the pane that it
/// shows, so a new client each half second keeps that input young, and no key reaches the pane.
struct Person<'a> {
    world: &'a World,
    left: Arc<AtomicBool>,
    clients: Option<JoinHandle<()>>,
}

impl<'a> Person<'a> {
    /// The person types at the pane with the box.
    fn sits_down(world: &'a World) -> Self {
        // A client must not change the size of the window, or the box is drawn again.
        let keep = ["set-window-option", "-t", SESSION, "window-size", "manual"];
        world.rig.tmux(&keep);
        let left = Arc::new(AtomicBool::new(false));
        let (socket, gone) = (world.rig.socket.clone(), Arc::clone(&left));
        let clients = std::thread::spawn(move || {
            let mut clients = VecDeque::new();
            while !gone.load(Ordering::Acquire) {
                clients.extend(tmux_attached_client(&socket, SESSION));
                // The end of a handle ends exactly that client.
                while clients.len() > 3 {
                    drop(clients.pop_front());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        let person = Self {
            world,
            left,
            clients: Some(clients),
        };
        person.looks_at(&world.pane);
        person
    }

    /// The person goes on typing, now at the pane of the teammate. Their last input at the box is
    /// older than `VIEW_GRACE`.
    fn turns_to_the_teammate(&self) {
        let pane = &self.world.sender;
        self.world.rig.tmux(&["select-pane", "-t", pane]);
        self.looks_at(pane);
        let turned = now();
        self.world.until("SETUP: the input at the box is old", || {
            now() - turned > VIEW_GRACE
        });
    }

    fn looks_at(&self, pane: &str) {
        self.world.until("SETUP: the person looks at a pane", || {
            let seen = ["list-clients", "-F", "#{pane_id}"];
            let seen = self.world.rig.tmux(&seen);
            !seen.is_empty() && seen.lines().all(|at| at == pane)
        });
    }
}

impl Drop for Person<'_> {
    fn drop(&mut self) {
        self.left.store(true, Ordering::Release);
        if let Some(clients) = self.clients.take() {
            let _ = clients.join();
        }
    }
}

/// Kills: silence, an alert for each cycle or each refused message, an alert without the session,
/// the seat or the time, an alert that quotes the draft, and an Enter or a `Ctrl-U` that "helps".
#[test]
fn a_draft_that_holds_up_a_delivery_is_told_once_by_the_second_cycle() {
    let world = World::new("box-once");
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-once");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    world.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// A draft of several rows holds up a delivery, and the owner is told.
#[track_caller]
fn several_rows_are_told(world: &World, channel: &str) {
    let from = now();
    world.leaves(LONG);
    assert_eq!(world.rows().len(), 3, "SETUP: a draft of three rows");
    let mut watch = Watch::start(world, channel);
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.cycles(2);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(LONG);
}

/// Kills: a check that can read a draft of one row only.
#[test]
fn a_draft_of_several_rows_is_told_too() {
    several_rows_are_told(&World::new("box-rows"), "box-rows");
}

/// Kills: a check that knows the box of one client only.
#[test]
fn a_draft_in_the_box_of_codex_is_told_too() {
    several_rows_are_told(&World::of_codex("box-codex"), "box-codex");
}

/// Kills: a check that forgets the one refusal that came before its first look at the box.
#[test]
fn a_delivery_refused_just_before_the_first_look_is_told_too() {
    let world = World::new("box-before");
    let from = now();
    world.types(DRAFT);
    world.refuses_a_message(OCCUPIED);
    // An interval of ten minutes, so the refusal is younger than that on the slowest machine.
    let mut watch = Watch::every(&world, "box-before", "600");
    world.told_nobody();
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.cycles(2);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a refusal that counts for ever. This one is older than one interval of a second.
#[test]
fn a_delivery_refused_long_before_the_first_look_tells_nobody() {
    let world = World::new("box-old");
    world.types(DRAFT);
    world.refuses_a_message(OCCUPIED);
    let refused = now();
    world.until("SETUP: the refusal is old", || now() > refused + 3);
    let mut watch = Watch::start(&world, "box-old");
    watch.cycles(3);
    world.told_nobody();
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a check that looks for the refusal only between the first two cycles of a draft.
#[test]
fn a_delivery_refused_after_many_cycles_is_told_at_the_next_one() {
    let world = World::new("box-late");
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-late");
    watch.cycles(3);
    world.told_nobody();
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    world.told_once(from);
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: one alert for the life of a watchdog or of a session, and a refusal of an earlier
/// blockage that counts for a new draft.
#[test]
fn a_free_box_ends_the_blockage_and_a_new_one_is_told_again() {
    let world = World::new("box-again");
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-again");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let first = world.told_once(from);
    world.clears();
    watch.cycles(1);

    // The journal counts in seconds, so the new draft starts in a later one than the refusal.
    let freed = now();
    world.until("SETUP: a later second", || now() > freed);
    world.types(SECOND);
    watch.cycles(3);
    assert_eq!(world.told(), [first], "the new draft held up nothing yet");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let told = world.told();
    assert_eq!(told.len(), 2, "a new blockage: {told:?}");
    world.is_named_in(&told[1], freed);
    watch.cycles(2);
    assert_eq!(world.told().len(), 2, "told once: {:?}", world.told());
    watch.stop();
    world.is_untouched(SECOND);
}

/// Kills: a box that cannot be read counted as free.
#[test]
fn a_box_that_cannot_be_read_is_no_all_clear() {
    let world = World::new("box-clear");
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-clear");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    world.hides();
    watch.cycles(2);
    world.shows(DRAFT);
    world.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    assert_eq!(world.told(), [alert], "the same blockage goes on");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a memory of the alert that ends with the process.
#[test]
fn a_new_watchdog_does_not_repeat_the_alert() {
    let world = World::new("box-restart");
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-restart-1");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.stop();

    let mut watch = Watch::start(&world, "box-restart-2");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    assert_eq!(world.told(), [alert], "the same blockage goes on");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: what an earlier watchdog saw of a blockage and never told, when it silences or doubles
/// the alert of the next one. No test asks the next one to remember that cycle or that refusal.
#[test]
fn after_a_restart_an_untold_blockage_is_told_once() {
    let world = World::new("box-between");
    let from = now();
    world.types(DRAFT);
    let watch = Watch::start(&world, "box-between-1");
    world.refuses_a_message(OCCUPIED);
    watch.stop();

    let mut watch = Watch::start(&world, "box-between-2");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.cycles(2);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: an alert under the hands of the person who types, and a silence for as long as a client
/// is attached or types at another pane.
#[test]
fn a_person_who_types_is_left_alone_and_the_alert_follows() {
    let world = World::new("box-person");
    let from = now();
    world.types(DRAFT);
    let person = Person::sits_down(&world);
    let mut watch = Watch::start(&world, "box-person");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    world.told_nobody();

    person.turns_to_the_teammate();
    watch.cycles(1);
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    world.told_once(from);
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a check that knows only the leads of ordinary sessions.
#[test]
fn the_box_of_an_orchestrator_is_told_too() {
    let world = World::new("box-orch");
    world.edit_meta(|meta| format!("{meta}meta_agent=true\nsweep_sec=0\n"));
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-orch");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.cycles(2);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a check that knows only the main seat of a session.
#[test]
fn the_box_of_the_colead_is_told_too() {
    let world = World::new("box-colead").colead();
    let from = now();
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-colead");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let alert = world.told_once(from);
    watch.cycles(2);
    assert_eq!(world.told(), [alert], "one alert for one blockage");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a refusal of one seat that counts for the box of the other.
#[test]
fn a_refusal_counts_only_for_the_seat_that_was_refused() {
    let lead = World::new("box-both");
    let colead = lead.colead();
    let from = now();
    lead.types(DRAFT);
    colead.types(SECOND);
    let mut watch = Watch::start(&lead, "box-both");
    lead.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    lead.told_once(from);
    colead.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    let told = lead.told();
    assert_eq!(told.len(), 2, "one alert for each box: {told:?}");
    colead.is_named_in(&told[1], from);
    watch.stop();
    lead.is_untouched(DRAFT);
    colead.is_untouched(SECOND);
}

/// Kills: an alert at first sight, and one for a box that is free again.
#[test]
fn a_draft_that_one_cycle_saw_tells_nobody() {
    let world = World::new("box-glimpse");
    world.types(DRAFT);
    world.refuses_a_message(OCCUPIED);
    let mut watch = Watch::start(&world, "box-glimpse");
    world.refuses_a_message(OCCUPIED);
    world.told_nobody();
    world.clears();
    watch.cycles(3);
    world.told_nobody();
    watch.stop();
    world.is_untouched("");
}

/// The box held no draft until now, whatever the screen showed. So the next cycle is the first that
/// sees one, and only the one after it tells the owner.
#[track_caller]
fn a_draft_starts_now(world: &World, mut watch: Watch<'_>, from: i64) {
    world.shows("");
    world.types(DRAFT);
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    world.told_nobody();
    world.refuses_a_message(OCCUPIED);
    watch.cycles(1);
    world.told_once(from);
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: an open question of the client that counts as unsent text, or as the first sight of it.
#[test]
fn an_open_dialog_is_no_unsent_text() {
    let world = World::new("box-dialog");
    let from = now();
    world.hides_behind(DIALOG, "esc to cancel");
    let mut watch = Watch::start(&world, "box-dialog");
    // The gate may name another reason than an occupied box here.
    world.refuses_a_message("");
    watch.cycles(3);
    world.told_nobody();
    a_draft_starts_now(&world, watch, from);
}

/// Kills: the hint that Claude Code draws in an empty box while a message waits in its own queue,
/// when that hint counts as the first sight of a draft. Only its look tells it from typed text.
#[test]
fn the_queue_hint_of_the_client_is_no_unsent_text() {
    let world = World::new("box-hint");
    let from = now();
    let rule = "─".repeat(400);
    let hint = format!(
        "fake transcript\r\n{rule}\r\n❯\u{a0}\u{1b}[7mP\u{1b}[0;2mress up to edit queued messages\
         \u{1b}[0m\r\n{rule}\r\n  🧠 fake-model\r\n  ⏵⏵ bypass permissions on\r\n"
    );
    world.hides_behind(&hint, "Press up to edit queued messages");
    let watch = Watch::start(&world, "box-hint");
    world.told_nobody();
    a_draft_starts_now(&world, watch, from);
}

/// Kills: an alert for every draft that a person leaves for a while.
#[test]
fn a_draft_that_held_up_no_delivery_tells_nobody() {
    let world = World::new("box-quiet");
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-quiet");
    watch.cycles(4);
    world.told_nobody();
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a line of the owner that only waits, counted as a refused delivery. The line comes after
/// the watchdog saw the draft, so a watchdog that counts only new waits fails too.
#[test]
fn a_chat_line_that_waits_for_the_box_tells_nobody() {
    let world = World::new("box-chat");
    world.types(DRAFT);
    let chat = world.opens_a_chat();
    let mut watch = Watch::start(&world, "box-chat");
    let line = ["send-keys", "-t", &chat, "-l", "please look at the build"];
    world.rig.tmux(&line);
    world.rig.tmux(&["send-keys", "-t", &chat, "Enter"]);
    let waits = || world.screen(&chat).contains(WAITS);
    world.until("SETUP: the line waits for the box", waits);
    watch.cycles(3);
    world.told_nobody();
    assert!(waits(), "SETUP: the line waited all the time");
    watch.stop();
    world.is_untouched(DRAFT);
}

/// Kills: a box that cannot be read counted as one that still holds the draft.
#[test]
fn a_box_that_cannot_be_read_tells_nobody() {
    let world = World::new("box-blind");
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-blind");
    world.refuses_a_message(OCCUPIED);
    world.hides();
    world.refuses_a_message(UNREADABLE);
    watch.cycles(3);
    world.told_nobody();
    watch.stop();
    world.shows(DRAFT);
    world.is_untouched(DRAFT);
}

/// Kills: an alert for each seat of the session. The owner asked for the leads.
#[test]
fn a_draft_of_a_spawned_worker_tells_nobody() {
    let world = World::of_a_worker("box-worker");
    world.types(DRAFT);
    let mut watch = Watch::start(&world, "box-worker");
    world.refuses_a_message(OCCUPIED);
    watch.cycles(3);
    world.told_nobody();
    watch.stop();
    world.is_untouched(DRAFT);
}

/// The slot and the launch of the seat of `world`.
fn place(world: &World) -> (&'static str, &'static str) {
    if world.seat == LEAD {
        ("main", "tok-main")
    } else {
        ("worker.0", "tok-peer")
    }
}

/// Add a row about the seat of `world` to the journal, in the form of the product.
fn books(world: &World, actor: &str, action: &str, reference: &str, summary: &str) {
    let (ts, seat, (slot, _)) = (Timestamp::now(), world.seat, place(world));
    let row = format!(
        r#"{{"ts":"{ts}","actor":"{actor}","actor_session":"{SESSION}","action":"{action}","target":"{seat}","target_slot":"{slot}","target_session":"{SESSION}","target_session_id":"{A}","ref":"{reference}","summary":"{summary}"}}"#
    );
    world.rig.append(SESSION, &row);
}

/// Record the instructions of both seats, or the watchdog pastes a turn into an idle empty box, and
/// a turn that lands ends an alert by itself.
fn holds_instructions(world: &World) {
    let dir = world.rig.dir(SESSION).display().to_string();
    let work = world.rig.scratch.display().to_string();
    let config = world.rig.config.display().to_string();
    for (slot, launch) in [("main", "tok-main"), ("worker.0", "tok-peer")] {
        let render = [ae::cli::CONTEXT, &dir, SESSION, &work, slot];
        let (code, text, err) = world
            .rig
            .run(&[&render[..], &["--global", &config]].concat(), None);
        assert_eq!(code, Some(0), "SETUP: the instructions of {slot}: {err}");
        let print = ae::install::sha256_hex(text.as_bytes());
        world.edit_meta(|meta| format!("{meta}instructions.{slot}={launch}:{print}\n"));
    }
}

/// An alert that no message reaches a seat, then a challenge that ae refused before its paste
/// because another delivery held the pane. Nothing was pasted, so the free box still ends the
/// alert. A paste that nobody saw submitted needs a delivery that lands, whatever follows it.
///
/// Kills: a later refusal before the paste read as doubt; a look that skips every row after the
/// alert, one that ends at the first refusal with a yes, and one that takes the words of a peer
/// for a refusal.
///
/// RED on `db054c22f` at the second alert of the lead. Its first alert is the healthy control, and
/// the colead is a guard.
#[test]
fn a_refusal_before_the_paste_after_an_alert_does_not_keep_it() {
    let lead = World::new("box-refused");
    let colead = lead.colead();
    holds_instructions(&lead);
    let rule = "─".repeat(400);
    let idle = format!(
        "✻ Crunched for 1s · done 4:01 PM\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  🧠 fake-model\r\n  \
         ⏵⏵ bypass permissions on\r\n"
    );
    for world in [&lead, &colead] {
        world.hides_behind(&idle, "Crunched for");
    }
    let challenge = |world: &World, summary: &str| {
        books(world, "watchdog", "done-challenge", place(world).1, summary);
    };
    let refused = "[unconfirmed] confirmation 1/2; refused pre-paste: target lock held";
    let alerts = |world: &World| {
        let ask = ["display-message", "-p", "-t", &world.pane, "#{pane_pid}"];
        let (slot, launch) = place(world);
        let start = format!("{slot}:{launch}:{}", world.rig.tmux(&ask).trim());
        let said = "nudge unreachable/occupied — 3 undelivered attempts (idle 10m)";
        books(world, "watchdog", "alert", &start, said);
    };
    let freed = || {
        let rows = lead.events();
        [LEAD, COLEAD].map(|seat| {
            let ends = rows.iter().filter(|row| row.action == "alert-cleared");
            ends.filter(|row| row.target.as_deref() == Some(seat))
                .count()
        })
    };

    challenge(&lead, refused);
    alerts(&lead);
    // A paste that nobody saw submitted, then the alert, then a refusal.
    challenge(&colead, "[unconfirmed] confirmation 1/2");
    alerts(&colead);
    challenge(&colead, refused);
    let mut watch = Watch::start(&lead, "box-refused");
    assert_eq!(freed(), [0, 0], "one look is not two: {}", lead.journal());
    watch.cycles(2);
    assert_eq!(freed(), [1, 0], "the control: {}", lead.journal());

    alerts(&lead);
    challenge(&lead, refused);
    // The alert, then a paste of a peer that quotes a refusal, then a refusal.
    alerts(&colead);
    let quoted = "[unconfirmed] see; refused pre-paste: target lock held";
    books(&colead, KID, "ask", "ask-1", quoted);
    challenge(&colead, refused);
    watch.cycles(1);
    assert_eq!(freed(), [1, 0], "one look is not two: {}", lead.journal());
    watch.cycles(1);
    assert_eq!(freed(), [2, 0], "nothing was pasted: {}", lead.journal());
    watch.cycles(2);
    assert_eq!(freed(), [2, 0], "once for each alert: {}", lead.journal());
    watch.stop();
}
include!("ownerreach_box.rs");
