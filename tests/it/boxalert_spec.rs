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
//! * It tells this once for each blockage, and again only after it saw the box free.
//! * While a client gave input on that pane within `VIEW_GRACE`, a person is typing: no alert.
//! * A box that cannot be read gives no alert and no all-clear.
//! * No key is pressed and nothing is cleared.
//!
//! Each world is a private tmux server with a fake client that draws a real input box, the real
//! `send` helper and the real watchdog. The watchdog runs one cycle for each signal of the test
//! (`--step-channel`), so a test counts cycles and never sleeps to wait for one. The fake client
//! logs every byte it reads, so that log proves that only the test pressed keys.
//!
//! What the ruling leaves open stays open here: each test that wants an alert lets a refusal fall
//! between two cycles that see the draft.
//!
//! RED on `d96423d98`, which never tells the owner about a box: the nine tests that read an alert
//! with `told_once`. GREEN there, as guards on the change: the four `..._tells_nobody` tests.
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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ae::events::Event;
use ae::harness_state::has_human_draft;
use ae::time::Timestamp;
use ae::tool::ToolKind;

use super::cli::{OwnedChild, bounded, tmux_attached_client};
use super::phase2::run_tmux;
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
const SECRET: &str = "quokka";

/// The frozen words of the alert.
const HOLDS: &str = "holds unsent text";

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

/// While `<receipt>.blind` stands, its screen has no prompt row, so nobody can read the box.
const BLIND: &str = r#"sub draw {
    my ($text) = @_;
    if (-e "$out.blind") { print "\e[H\e[2Jfake output\r\nstill working\r\n"; return; }"#;

fn now() -> i64 {
    Timestamp::now().epoch()
}

/// A session whose one seat has the box under test.
struct World {
    rig: Rig,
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
        let fake = edit_once(&fake, "sub draw {\n    my ($text) = @_;", BLIND);
        let fake = edit_once(&fake, ABOVE[0], ABOVE[1]);
        let fake = edit_once(&fake, BELOW[0], BELOW[1]);
        fs::write(&agent, fake).expect("SETUP: the fake client with a key log");
        let [pane, sender] = rig.create(SESSION, A);
        let receipt = rig.receipt(A, LEAD);
        Self {
            rig,
            seat: LEAD,
            pane,
            sender,
            receipt,
            typed: RefCell::default(),
        }
    }

    /// The box of the colead, the second seat of the session.
    fn of_the_colead(tag: &str) -> Self {
        let mut world = Self::new(tag);
        world.receipt = world.rig.receipt(A, COLEAD);
        std::mem::swap(&mut world.pane, &mut world.sender);
        world.seat = COLEAD;
        world
    }

    /// The box of a spawned worker: the second seat of the session becomes one.
    fn of_a_worker(tag: &str) -> Self {
        let mut world = Self::of_the_colead(tag);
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

    fn screen(&self) -> String {
        self.rig.tmux(&["capture-pane", "-p", "-t", &self.pane])
    }

    /// The text in the box, or `None` while the screen shows no box.
    fn shown(&self) -> Option<String> {
        self.screen()
            .lines()
            .find_map(|row| row.strip_prefix('❯'))
            .map(|text| text.trim().to_owned())
    }

    /// A person presses `keys`, which reach the box as `bytes`.
    fn presses(&self, keys: &[&str], bytes: &str) {
        let mut args = vec!["send-keys", "-t", self.pane.as_str()];
        args.extend_from_slice(keys);
        self.rig.tmux(&args);
        self.typed.borrow_mut().push_str(bytes);
    }

    fn types(&self, text: &str) {
        self.presses(&["-l", text], text);
        self.until("SETUP: the draft is in the box", || {
            self.shown().as_deref() == Some(text)
        });
        let screen = self.screen();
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

    /// From now on the screen shows no box. What the box holds stays.
    fn hides(&self) {
        fs::write(self.receipt.with_extension("blind"), "").expect("SETUP: hide the box");
        self.presses(&["C-l"], "\u{c}");
        self.until("SETUP: no box on the screen", || self.shown().is_none());
    }

    fn shows(&self, text: &str) {
        fs::remove_file(self.receipt.with_extension("blind")).expect("SETUP: show the box");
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
        let out = self
            .rig
            .command(Some(&self.sender))
            .env("AE_SEND_DEFER_SEC", "1")
            .args([at.as_str(), "send", self.seat, "please look at the build"])
            .output()
            .expect("SETUP: the send helper");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.code() == Some(1) && err.contains(why),
            "SETUP: a delivery refused with {why:?}: {err}"
        );
        assert_eq!(self.refusals(why), before + 1, "SETUP: {}", self.journal());
        assert!(!err.contains(SECRET), "the sender reads the draft: {err}");
    }

    /// Each row in which the watchdog tells the owner about unsent text.
    fn told(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter(|row| row.actor == "watchdog" && row.action == "chat" && row.target.is_none())
            .filter_map(|row| row.summary)
            .filter(|text| text.contains(HOLDS))
            .collect()
    }

    #[track_caller]
    fn told_nobody(&self) {
        let told = self.told();
        assert!(told.is_empty(), "nobody is told: {told:?}");
    }

    /// The one alert so far. It names the session, the seat and since when: a time of day in UTC
    /// from `from` until now.
    #[track_caller]
    fn told_once(&self, from: i64) -> String {
        let told = self.told();
        assert_eq!(told.len(), 1, "one alert: {told:?}\n{}", self.journal());
        let text = told[0].clone();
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
        text
    }

    /// Only the test pressed keys, nothing was submitted, and the box holds `text`.
    #[track_caller]
    fn is_untouched(&self, text: &str) {
        let keys = fs::read_to_string(self.receipt.with_extension("keys")).expect("the key log");
        assert_eq!(keys, *self.typed.borrow(), "only the test pressed keys");
        assert!(!self.receipt.exists(), "nothing was submitted");
        assert_eq!(self.shown().as_deref(), Some(text), "the box is unchanged");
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
    channel: String,
    child: Option<OwnedChild>,
    steps: Stepper,
}

impl<'a> Watch<'a> {
    /// Start it and let it finish its first cycle.
    fn start(world: &'a World, channel: &str) -> Self {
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
            .args(["--interval", "1", "--step-channel", channel])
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
            channel: channel.to_owned(),
            child: Some(child),
            steps: Stepper::new(&world.rig.socket, channel),
        };
        watch.steps.ready();
        watch
    }

    fn cycles(&mut self, count: u64) {
        self.steps.steps(count);
    }

    /// It is gone, and the session is as it was.
    fn stop(self) {
        drop(self);
    }
}

impl Drop for Watch<'_> {
    /// A watchdog ends at the first cycle that finds no meta. Its waiter must be released before
    /// the tmux server goes, also after a failed assertion, so nothing here may panic.
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let meta = self.world.rig.dir(SESSION).join("meta");
        let saved = fs::read(&meta);
        let _ = fs::remove_file(&meta);
        let socket = self.world.rig.socket.display().to_string();
        let signal = ["-S", &socket, "wait-for", "-S", &self.channel].map(str::to_owned);
        let _ = run_tmux(&signal, &self.world.rig.scratch);
        let _ = bounded(child, CEILING);
        if let Ok(saved) = saved {
            let _ = fs::write(&meta, saved);
        }
    }
}

/// A person at the terminal. Attaching counts as input of a client, so a new client each half
/// second keeps that input young, and no key reaches the pane.
struct Person {
    left: Arc<AtomicBool>,
    clients: Option<JoinHandle<()>>,
}

impl Person {
    fn sits_down(world: &World) -> Self {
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
            left,
            clients: Some(clients),
        };
        world.until("SETUP: a client looks at the pane", || {
            world
                .rig
                .tmux(&["list-clients", "-F", "#{pane_id}"])
                .lines()
                .any(|pane| pane == world.pane)
        });
        person
    }

    /// The person is gone, and their last input is older than `VIEW_GRACE`.
    fn leaves(self, world: &World) {
        drop(self);
        let last = now();
        world.until("SETUP: the last input is old", || {
            now() - last >= VIEW_GRACE
        });
    }
}

impl Drop for Person {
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
    assert_eq!(world.told().len(), 2, "a new blockage: {:?}", world.told());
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

/// Kills: a restart between the two cycles that loses the alert or doubles it.
#[test]
fn a_restart_between_the_two_cycles_still_tells_once() {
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

/// Kills: an alert under the hands of the person who types, and a silence that outlasts them.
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

    person.leaves(&world);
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
    let world = World::of_the_colead("box-colead");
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
