//! FROZEN ACCEPTANCE (owed, D1 to D8): a message that ae itself owes to a seat or a spawner stays owed
//! until it landed or lost its reason. ae never drops it silently.
//!
//! Oracle: the rulings D1 to D8 of 28 and 29 December 2026.
//!
//! * D1. A turn with new instructions that nobody could confirm is never pasted again for the same text.
//!   The mate of the pair is told once: the seat, what is missing and what to look at. Without a mate
//!   the owner is told. A turn that lands ends the debt.
//! * D2. A checkpoint request and a quota advisory stay owed while the refusals are retryable, with at
//!   most one try for each cycle. They end when they land, when the window has reset, or when the seat
//!   is gone. The journal gets a row for the first refusal and one for the end. The other refusals
//!   write none (D7). A reading that is only old is no end, whatever its age (D8). A repeated try does
//!   not wait for a free box, because the watchdog is one thread and other seats need it.
//! * D3. A brief that ae gave up is told to its spawner once, and the notice is retried until it lands.
//!   An append to the journal that failed is made up for. The event that `spawn` promises comes.
//! * D4. The notice about a dead worker follows the same rule. Only its first try waits for a free box.
//!   An uncertain try is not repeated, and `ae brief` calls it uncertain. A try that found no pane is a
//!   refusal and not uncertain.
//! * D5. `ae rename` restarts a chat or app window only when its composer is empty. Else the window runs
//!   on, and the rename says which window still shows the old name and how it is refreshed. The window
//!   finds the session by its id, so the owner can still send the line.
//! * D6. An alert "unreachable" that a refusal before the paste caused ends when the seat was idle with
//!   an empty box for two cycles in a row. After an unconfirmed paste only a delivery that lands ends it.
//! * The watchdog cycle carries the retries. No notice goes to the phone, except D1 without a mate.
//!
//! Each world is a private tmux server with fake clients, the real helpers and the real watchdog. The
//! watchdog runs one cycle for each signal of the test (`--step-channel`), so a test counts cycles. Times
//! are data: the age of a brief, of a reading or of an alert stands in the file that ae reads. A fake
//! client logs every paste when it ends, before any Enter, so that log proves how often a text came.
//!
//! The slice small138 adds to these rulings. A9: the owner hears of an unreachable lead with an empty box
//! when the last failed attempt was an unconfirmed paste. S3: a notice about a slim start stays owed for
//! three tries when ae does not find the lead. A refused notice is never the cause of an alert.
//!
//! The slice recoverhint widens D6. A seat that had no turn since its start counts too: no turn runs
//! there, and its empty box takes a message. The end of the alert also ends the count of failed tries, so
//! the next reminder is sent. That holds for each count: of the reminders, of the questions to a seat
//! that waits or is done, and of the news about the target of a wait.
//!
//! Both looks at a free box must see the same start of the tool. ae knows a start when `ps` names the tool.
//! Two unknown starts are the same, so an unknown start alone keeps no alert standing, as in v2026.12.142.
//! Two different known starts are not the same, and neither are a known and an unknown one, in either order.
//!
//! The slice alertreset gives the last three counts that rule for each end of the alert: a message that
//! lands, a record of the seat itself and a new start of its tool end them too. An end counts for its own
//! seat alone. Without a standing alert no such row changes a count.
//!
//! The slice alertreset2 closes the states in which ae neither tries nor calls for the owner. The count of
//! refused reminders follows the same rule, also when the alert ends while no watchdog runs. A session
//! that starts again leaves its alerts and refused tries behind, whether or not ae had booked an alert. What
//! a seat declared, was asked and answered stays. A new watchdog alone is no such start. After such an end or
//! start ae tries first, and three new refusals make one call.
//!
//! The slice alertreset3 gives the count of reminders that arrived the same rule. ae calls for the owner
//! when a seat does nothing after them. When that alert ends, the count ends with it, and the seat has a new
//! idle time before the next reminder. A seat that comes back from the dead gets no second call either: the
//! death hid its older alert and did not end it.
//!
//! RED and GREEN are read from the code of `eaa9d01a2` and were not run, because the brief allows no
//! build. GREEN there, as guards on the change, are the tests whose doc comment starts with "Guard".
//! All others are RED, and each says why.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures build a private world, read its files and fail on setup errors"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ae::brief_retry::{Phase, Record};
use ae::events::Event;
use ae::harness_state::{HarnessState, classify};
use ae::time::Timestamp;
use ae::tool::ToolKind;

use super::app_mode::writing;
use super::cli::{OwnedChild, bounded};
use super::renametell_routing_spec::{A, B, CEILING, Rig};
use super::watchdog_step::Stepper;

include!("ownerreach_phone.rs");

const SESSION: &str = "harbour";
const LEAD: &str = "lead";
const COLEAD: &str = "colead";
const KID: &str = "kid";
/// The slot of each seat and its launch.
const SEATS: [(&str, &str, &str); 3] = [
    (LEAD, "main", "tok-main"),
    (COLEAD, "worker.0", "tok-peer"),
    (KID, "spawned.0", "tok-kid"),
];

/// What a person left in a box.
const DRAFT: &str = "quokka half a thought";
/// A question in the place of a box. Its arrow is no prompt.
const QUESTION: &str =
    "Experimental setup\n\nEnable experimental tool sandboxing?\n\n❯ Yes\n  No\n";
/// The task of the worker, and the file that keeps it when ae cannot hand it over.
const ORDER: &str = "count the crates in the harbour";
const KEPT: &str = "undelivered.kid.txt";

/// How a turn with new instructions starts.
const TURN: &str = "INSTRUCTIONS UPDATE (ae ";
/// The words that tell the owed messages apart.
const DEAD: &str = "worker kid is DEAD";
const ASK: &str = "Checkpoint NOW";
const ADVICE: &str = "quota: ";

const ASK_ACTION: &str = "quota-checkpoint";
const ADVICE_ACTION: &str = "quota-advisory";
/// `send` refused before the paste, so the watchdog may try again.
const REFUSES: &str = "echo 'ae-send: retryable-before-submit'; exit 1";
/// `send` ended without any word about the paste.
const UNSURE: &str = "exit 3";

/// The conversation of a slim worker.
const TALK: &str = "0199c0de-7777-4890-abcd-000000000001";
/// A launch of the worker in the form that ae gives it.
const LAUNCH: &str = "0199c0de-7777-4890-abcd-ef0123456789";

/// The words that end an unreachable alert without a delivery.
const FREE_AGAIN: &str = "the box is free again";

const POLL: Duration = Duration::from_millis(25);

/// A fake Claude Code with an idle frame. It logs each paste to `.pastes` when the paste ends, and each
/// submitted text to its receipt. While `.swallow` stands it ignores Enter. While `.screen` stands it
/// shows that text in the place of its box. While `.fresh` stands it had no turn yet and shows that text
/// above its box. The first submitted text ends that. While `.named` stands, `ps` gives the process that
/// name, and the status row shows it. `Ctrl-U` empties the box, `Ctrl-L` draws it again.
const AGENT: &str = r#"#!/usr/bin/perl
use strict; use warnings; use FindBin;
my $out = (@ARGV && $ARGV[0] =~ m{^/}) ? $ARGV[0] : "$FindBin::Bin/spawned";
system('stty raw -echo 2>/dev/null');
binmode(STDIN, ':raw'); binmode(STDOUT, ':raw'); $| = 1;
my $border = "\xe2\x94\x80" x 1199;
my ($buf, $from, $pasting) = ('', 0, 0);
sub keeps {
    my ($path, $text) = @_;
    open(my $log, '>>', $path) or die; binmode($log); print $log $text, "\0"; close($log) or die;
}
sub draw {
    print "\e[H\e[2J\e[?2004h";
    my $as = '';
    if (open(my $name, '<', "$out.named")) { $0 = <$name>; $as = " as $0"; }
    if (open(my $other, '<:raw', "$out.screen")) {
        local $/; my $text = <$other>; $text =~ s/\r?\n/\r\n/g; print $text; return;
    }
    my $text = $buf; $text =~ s/[\r\n]/ /g;
    my $above = "✻ Crunched for 1s · done 4:01 PM";
    if (open(my $start, '<:raw', "$out.fresh")) { local $/; $above = <$start>; $above =~ s/\r?\n/\r\n/g; }
    print "$above\r\n$border\r\n\e[1m❯\e[0m $text\r\n$border\r\n🧠 fake-model xhigh ~/x$as\r\n⏵⏵ bypass permissions on\r\n";
}
draw();
while (sysread(STDIN, my $ch, 1)) {
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; $from = length($buf); next; }
    if ($buf =~ s/\e\[201~\z//) { $pasting = 0; keeps("$out.pastes", substr($buf, $from)); draw(); next; }
    if ($pasting) { $buf =~ s/\r\z/\n/; next; }
    if ($ch eq "\x15") { $buf = ''; draw(); next; }
    if ($ch eq "\x0c") { chop($buf); draw(); next; }
    if ($ch eq "\r" || $ch eq "\n") {
        chop($buf);
        next if -e "$out.swallow";
        keeps($out, $buf); unlink("$out.fresh"); $buf = ''; draw(); next;
    }
    # Half an escape sequence must not reach the frame.
    draw() unless $buf =~ /\e(?:\[|\[2|\[20|\[200)?\z/;
}
"#;

fn now() -> i64 {
    Timestamp::now().epoch()
}

/// The slot of `seat` and its launch.
fn place(seat: &str) -> (&'static str, &'static str) {
    SEATS
        .iter()
        .find(|(name, ..)| *name == seat)
        .map(|(_, slot, launch)| (*slot, *launch))
        .expect("SETUP: a seat of this world")
}

/// A session with a lead, a colead and a worker. All three boxes are empty and idle.
struct World {
    rig: Rig,
    lead: String,
    colead: String,
    kid: String,
}

impl World {
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        fs::write(rig.scratch.join("claude"), AGENT).expect("SETUP: the fake client");
        let [lead, colead] = rig.create(SESSION, A);
        let mut world = Self {
            rig,
            lead,
            colead,
            kid: String::new(),
        };
        world.opens_the_kid();
        let (slot, launch) = place(KID);
        for (key, value) in [
            ("seat", KID),
            ("profile", "fake"),
            ("agent_bin", "claude"),
            ("harness_session", "pending"),
            ("launch_id", launch),
        ] {
            world.records(&format!("{key}.{slot}"), value);
        }
        for seat in [LEAD, COLEAD] {
            world.widens(seat);
        }
        world
    }

    /// The worker runs in a window of its own.
    fn opens_the_kid(&mut self) {
        let agent = self.rig.scratch.join("claude");
        let receipt = self.rig.receipt(A, KID);
        let run = format!("exec perl {} {}", agent.display(), receipt.display());
        let target = format!("{SESSION}:");
        let made = ["new-window", "-dP", "-F", "#{pane_id}", "-t", &target, &run];
        self.rig.tmux(&made).trim().clone_into(&mut self.kid);
        let (slot, _) = place(KID);
        for (name, value) in [("@ae_slot", slot), ("@ae_agent", KID)] {
            let stamp = ["set-option", "-p", "-t", &self.kid, name, value];
            self.rig.tmux(&stamp);
        }
        self.records(&format!("pane.{slot}"), &self.kid);
        self.widens(KID);
    }

    /// ae starts the worker again, in a new window and with a new launch. `ae _run` writes a row about
    /// the conversation of each start, and that row ends the death of the seat. The fake client writes
    /// none, so this writes it with the words of the product.
    fn starts_the_kid_again(&mut self) {
        self.opens_the_kid();
        let (slot, _) = place(KID);
        self.records(&format!("launch_id.{slot}"), LAUNCH);
        let chosen = ae::conversation::Record {
            start: ae::conversation::Start::New,
            start_key: self.start_of(KID, LAUNCH),
            prior: None,
            id: "pending".into(),
        };
        let seat = ae::effort_journal::DiscardSeat {
            session: SESSION,
            session_id: A,
            slot,
            agent: KID,
        };
        let row = ae::effort_journal::line(
            Timestamp::now(),
            &seat,
            ae::conversation::action(chosen.start),
            &ae::conversation::reference(&chosen),
            "kid start chose pending",
        );
        let read = Event::parse_line(&row).map(|event| ae::conversation::decode(&event));
        assert_eq!(read, Ok(Some(Ok(chosen))), "SETUP: the row of a start");
        self.rig.append(SESSION, &row);
    }

    /// `seat` runs with `launch`. Returns the name of this start, as the journal writes it.
    fn start_of(&self, seat: &str, launch: &str) -> String {
        let ask = [
            "display-message",
            "-p",
            "-t",
            self.pane(seat),
            "#{pane_pid}",
        ];
        let pid = self.rig.tmux(&ask);
        format!("{}:{launch}:{}", place(seat).0, pid.trim())
    }

    /// Each message fits on one row, and the box is empty and idle.
    fn widens(&self, seat: &str) {
        let pane = self.pane(seat);
        let wide = ["resize-window", "-t", pane, "-x", "1200", "-y", "40"];
        self.rig.tmux(&wide);
        self.until("SETUP: the client runs", || {
            self.screen(pane).contains("fake-model")
        });
        self.rig.tmux(&["send-keys", "-t", pane, "C-l"]);
        self.until("SETUP: an empty box of an idle client", || self.idles(seat));
    }

    fn pane(&self, seat: &str) -> &str {
        match seat {
            LEAD => &self.lead,
            COLEAD => &self.colead,
            _ => &self.kid,
        }
    }

    fn screen(&self, pane: &str) -> String {
        self.rig.tmux(&["capture-pane", "-p", "-t", pane])
    }

    fn idles(&self, seat: &str) -> bool {
        classify(&self.screen(self.pane(seat)), ToolKind::Claude) == HarnessState::Idle
    }

    fn records(&self, key: &str, value: &str) {
        let dir = self.rig.dir(SESSION);
        ae::meta::rewrite(&dir, key, Some(value)).expect("SETUP: a row of the meta");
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

    /// How many rows of the journal hold the words `about`.
    fn rows(&self, about: &str) -> usize {
        let journal = self.journal();
        journal.lines().filter(|row| row.contains(about)).count()
    }

    #[track_caller]
    fn until(&self, what: &str, met: impl Fn() -> bool) {
        let deadline = Instant::now() + CEILING;
        while !met() {
            assert!(Instant::now() < deadline, "{what}: {}", self.journal());
            std::thread::sleep(POLL);
        }
    }

    /// A person leaves a draft in the box of `seat`.
    fn types(&self, seat: &str) {
        let pane = self.pane(seat);
        self.rig.tmux(&["send-keys", "-t", pane, "-l", DRAFT]);
        self.until("SETUP: the draft is in the box", || {
            self.screen(pane).contains(DRAFT)
        });
    }

    /// The person deletes what stands in the box of `seat`.
    fn clears(&self, seat: &str) {
        self.rig.tmux(&["send-keys", "-t", self.pane(seat), "C-u"]);
        self.until("SETUP: the box is empty", || self.idles(seat));
    }

    /// The texts with the words `about` that were pasted into the box of `seat`, submitted or not.
    fn pasted(&self, seat: &str, about: &str) -> Vec<String> {
        let log = self.rig.receipt(A, seat).with_extension("pastes");
        fs::read_to_string(log)
            .unwrap_or_default()
            .split('\0')
            .filter(|text| !text.is_empty() && text.contains(about))
            .map(str::to_owned)
            .collect()
    }

    /// `seat` got the owed message with the words `about` exactly `count` times.
    #[track_caller]
    fn got(&self, seat: &str, about: &str, count: usize) {
        let texts = self.pasted(seat, about);
        let journal = self.journal();
        assert_eq!(
            texts.len(),
            count,
            "{seat}, {about:?}: {texts:?}\n{journal}"
        );
    }

    /// The box of `seat` refuses the owed messages with the words `about` in eight cycles. The journal
    /// gets a row for the first refusal of each message and none for the others.
    #[track_caller]
    fn is_refused(&self, watch: &mut Watch, seat: &str, about: &[&str]) {
        watch.cycles(2);
        let before = self.events().len();
        watch.cycles(6);
        for words in about {
            self.got(seat, words, 0);
        }
        let (events, journal) = (self.events(), self.journal());
        let refusals = events
            .iter()
            .filter(|row| row.action == "delivery-abandoned")
            .filter(|row| row.target.as_deref() == Some(seat))
            .count();
        assert_eq!(refusals, about.len(), "only the first refusals: {journal}");
        let more = events.len() - before;
        assert!(more < 6, "{more} rows in six cycles: {journal}");
    }

    /// The box of `seat` takes each paste. While `ignores` holds it ignores Enter.
    fn ignores_enter(&self, seat: &str, ignores: bool) {
        let swallow = self.rig.receipt(A, seat).with_extension("swallow");
        let done = if ignores {
            fs::write(swallow, "")
        } else {
            fs::remove_file(swallow)
        };
        done.expect("SETUP: how the box takes Enter");
    }

    /// The lead and the colead hold the instructions of now, so ae owes them no turn about these.
    fn holds_instructions(&self) {
        let dir = self.rig.dir(SESSION).display().to_string();
        let work = self.rig.scratch.display().to_string();
        let config = self.rig.config.display().to_string();
        for seat in [LEAD, COLEAD] {
            let (slot, launch) = place(seat);
            let render = [
                ae::cli::CONTEXT,
                &dir,
                SESSION,
                &work,
                slot,
                "--global",
                &config,
            ];
            let (code, text, err) = self.rig.run(&render, None);
            assert_eq!(code, Some(0), "SETUP: the instructions of {seat}: {err}");
            let print = ae::install::sha256_hex(text.as_bytes());
            self.records(
                &format!("instructions.{slot}"),
                &format!("{launch}:{print}"),
            );
        }
    }

    /// The journal says that `spawner` started the worker at `at`.
    fn was_spawned_by(&self, spawner: &str, at: i64) {
        let (ts, (own, _), (slot, _)) = (Timestamp::from_epoch(at), place(spawner), place(KID));
        self.rig.append(
            SESSION,
            &format!(
                r#"{{"ts":"{ts}","actor":"{spawner}","actor_slot":"{own}","actor_session":"{SESSION}","actor_session_id":"{A}","action":"spawn","target":"{KID}","target_slot":"{slot}","target_session":"{SESSION}","target_session_id":"{A}","ref":"spawn-{slot}","summary":"{ORDER}"}}"#
            ),
        );
    }

    /// `spawner` started the worker 31 minutes ago, and ae has kept the brief since then. That is over
    /// the 30 minutes that `spawn` names.
    fn keeps_an_old_brief_of(&self, spawner: &str) {
        let created = now() - 31 * 60;
        self.was_spawned_by(spawner, created);
        let (slot, launch) = place(KID);
        let record = Record {
            slot: slot.into(),
            reference: format!("spawn-{slot}"),
            pane: self.kid.clone(),
            launch_id: launch.into(),
            actor: spawner.into(),
            attempts: 0,
            created,
            phase: Phase::Armed,
            body: ORDER.into(),
        };
        let dir = self.rig.dir(SESSION);
        ae::brief_retry::publish(&dir, &record).expect("SETUP: the record of the brief");
        fs::write(dir.join(KEPT), ORDER).expect("SETUP: the kept brief");
    }

    /// How often the journal says that ae gave up the brief of `name`.
    fn gave_up(&self, name: &str) -> usize {
        self.events()
            .iter()
            .filter(|row| row.action == "brief-gave-up" && row.target.as_deref() == Some(name))
            .count()
    }

    fn brief(&self) -> String {
        let (code, text, err) = self.rig.run(&["brief", SESSION], Some(&self.lead));
        assert_eq!(code, Some(0), "SETUP: `ae brief`: {err}");
        text
    }

    /// The proven orchestrator runs beside the session. Returns its directory.
    fn with_a_role(&self) -> PathBuf {
        self.rig.create("orchestrator", B);
        let dir = self.rig.dir("orchestrator");
        let meta = dir.join("meta");
        let text = fs::read_to_string(&meta).expect("SETUP: the meta of the orchestrator");
        fs::write(&meta, text + &role_rows(&self.rig.root)).expect("SETUP: its role");
        dir
    }
}

/// The real watchdog of the session. It runs one cycle for each signal of the test.
struct Watch {
    meta: PathBuf,
    child: Option<OwnedChild>,
    stepper: Option<Stepper>,
}

impl Watch {
    /// Start it and let it finish its first cycle. ae owes nobody instructions. Each watchdog of a
    /// world needs its own `channel`.
    fn start(world: &World, channel: &str) -> Self {
        world.holds_instructions();
        let watch = Self::begin(world, channel);
        for seat in [LEAD, COLEAD] {
            world.got(seat, TURN, 0);
        }
        watch
    }

    /// The same without a look at the instructions.
    fn begin(world: &World, channel: &str) -> Self {
        Self::paced(world, channel, "999999")
    }

    /// The same, and a seat whose screen shows no idle box gets a reminder after `quiet` seconds.
    fn paced(world: &World, channel: &str, quiet: &str) -> Self {
        let log = |name: &str| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(world.rig.scratch.join(name))
                .expect("SETUP: a log of the watchdog")
        };
        let dir = world.rig.dir(SESSION);
        let child = world
            .rig
            .command(None)
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&dir)
            .args(["--interval", "1", "--step-channel", channel])
            .args(["--stale-secs", quiet, "--idle-nudge-secs", "0"])
            .args(["--tg-supervise-secs", "0"])
            .env("AE_SEND_DEFER_SEC", "1")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(log("watch.out"))
            .stderr(log("watch.err"))
            .spawn()
            .expect("SETUP: the real watchdog");
        let mut stepper = Stepper::new(&world.rig.socket, channel);
        stepper.ready();
        Self {
            meta: dir.join("meta"),
            child: Some(child),
            stepper: Some(stepper),
        }
    }

    fn cycles(&mut self, count: u64) {
        self.stepper
            .as_mut()
            .expect("a watchdog that runs")
            .steps(count);
    }

    /// It is gone, and the session is as it was.
    fn stop(self) {
        drop(self);
    }

    /// It ends without a clean stop, so what it wrote on the panes stays there for the next one.
    fn crashes(mut self) {
        drop(self.child.take());
    }
}

impl Drop for Watch {
    /// A watchdog ends at the first cycle that finds no meta. The stepper signals that cycle when
    /// it goes. This runs after a failed assertion too, so nothing here may panic.
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let saved = fs::read(&self.meta);
        let _ = fs::remove_file(&self.meta);
        drop(self.stepper.take());
        let _ = bounded(child, CEILING);
        if let Ok(saved) = saved {
            let _ = fs::write(&self.meta, saved);
        }
    }
}

/// D1: a turn with new instructions that nobody could confirm.
mod instructions {
    use super::*;

    /// A part of the word that each notice about such a turn needs.
    const ABOUT: &str = "nstruction";

    impl World {
        /// `seat` holds other instructions than those of now, so ae owes it a turn. Its box ignores
        /// Enter, so nobody can confirm that turn.
        fn cannot_confirm_a_turn(&self, seat: &str) {
            self.holds_instructions();
            let ((slot, launch), others) = (place(seat), "0".repeat(64));
            self.records(
                &format!("instructions.{slot}"),
                &format!("{launch}:{others}"),
            );
            self.ignores_enter(seat, true);
        }

        /// The lead is alone in the lead pair.
        fn loses_the_mate(&self) {
            let meta = self.rig.dir(SESSION).join("meta");
            let text = fs::read_to_string(&meta).expect("SETUP: the meta");
            let rows = text.lines().filter(|row| !row.contains(".worker.0="));
            let solo = rows.collect::<Vec<_>>().join("\n") + "\n";
            fs::write(&meta, solo.replace("layout=lead-pair", "layout=vertical"))
                .expect("SETUP: a lead without a mate");
            self.rig.tmux(&["kill-pane", "-t", &self.colead]);
        }

        /// The notices to `mate` about the instructions of the other lead. A turn of its own is none:
        /// that one names itself with the words of [`TURN`].
        fn hears(&self, mate: &str) -> Vec<String> {
            let mut texts = self.pasted(mate, ABOUT);
            texts.retain(|text| !text.contains(TURN));
            texts
        }
    }

    /// `said` names `seat`, the instructions and what to look at.
    #[track_caller]
    fn is_named_in(said: &str, seat: &str) {
        let text = said.to_lowercase();
        let words: Vec<&str> = text.split(|at: char| !at.is_alphanumeric()).collect();
        assert!(words.contains(&seat), "it names {seat}: {said}");
        assert!(text.contains(ABOUT), "it names what is missing: {said}");
        let places = ["peek", "pane", "box", "window", "screen", "list"];
        let is_place = places.iter().any(|place| words.contains(place));
        assert!(is_place, "it names what to look at: {said}");
    }

    /// RED on the base: it writes a row and tells nobody.
    ///
    /// Kills: silence about a lead that perhaps never read its instructions, a second paste of the same
    /// text, a notice for each cycle or each watchdog, and one on the phone although a mate is there.
    #[test]
    fn the_mate_hears_once_of_a_turn_that_nobody_could_confirm() {
        let world = World::new("owed-turn");
        let role = world.with_a_role();
        world.cannot_confirm_a_turn(LEAD);
        let mut watch = Watch::begin(&world, "owed-turn-a");
        watch.cycles(4);
        world.got(LEAD, TURN, 1);
        let told = world.hears(COLEAD);
        assert_eq!(told.len(), 1, "one notice: {told:?}\n{}", world.journal());
        is_named_in(&told[0], LEAD);
        world.ignores_enter(LEAD, false);
        world.clears(LEAD);
        watch.cycles(3);
        watch.stop();
        let mut watch = Watch::begin(&world, "owed-turn-b");
        watch.cycles(3);
        world.got(LEAD, TURN, 1);
        assert_eq!(world.hears(COLEAD), told, "no second notice");
        for dir in [role, world.rig.dir(SESSION)] {
            let phone = phone_gets(&dir, ABOUT);
            assert!(phone.is_empty(), "{}: {phone:?}", dir.display());
        }
    }

    /// Here the turn of the colead is the uncertain one, so the lead is the mate.
    ///
    /// RED on the base: it tells nobody.
    ///
    /// Kills: a notice that ends with a number of refusals or with its watchdog, one that is pasted
    /// again after it landed, one that always goes to the colead, and a journal that grows with each
    /// refused try.
    #[test]
    fn a_notice_to_the_mate_stays_owed_until_it_lands() {
        let world = World::new("owed-turn-held");
        world.cannot_confirm_a_turn(COLEAD);
        world.types(LEAD);
        let mut watch = Watch::begin(&world, "owed-turn-held-a");
        world.is_refused(&mut watch, LEAD, &[ABOUT]);
        watch.stop();
        let mut watch = Watch::begin(&world, "owed-turn-held-b");
        watch.cycles(1);
        world.clears(LEAD);
        for _ in 0..2 {
            watch.cycles(3);
            let told = world.hears(LEAD);
            assert_eq!(told.len(), 1, "one notice: {told:?}\n{}", world.journal());
            is_named_in(&told[0], COLEAD);
        }
        world.got(COLEAD, TURN, 1);
    }

    /// The proven orchestrator runs beside a session with a lead and a worker, but without a colead.
    ///
    /// RED on the base: it tells nobody.
    ///
    /// Kills: silence when no mate is there, a notice without the session, and one more for each
    /// cycle or each watchdog.
    #[test]
    fn the_owner_hears_once_of_a_lead_without_a_mate() {
        let world = World::new("owed-turn-solo");
        let role = world.with_a_role();
        world.cannot_confirm_a_turn(LEAD);
        world.loses_the_mate();
        let mut watch = Watch::begin(&world, "owed-turn-solo-a");
        watch.cycles(4);
        world.got(LEAD, TURN, 1);
        let told = phone_gets(&role, ABOUT);
        assert_eq!(told.len(), 1, "one notice: {told:?}\n{}", world.journal());
        is_named_in(&told[0], LEAD);
        assert!(told[0].contains(SESSION), "it names the session: {told:?}");
        watch.stop();
        let mut watch = Watch::begin(&world, "owed-turn-solo-b");
        watch.cycles(3);
        for dir in [role, world.rig.dir(SESSION)] {
            let more = phone_gets(&dir, ABOUT);
            assert!(more.is_empty(), "{}: {more:?}", dir.display());
        }
        world.got(KID, ABOUT, 0);
    }

    /// The mate has a draft in its box, so it cannot be told. Then the lead gets newer instructions,
    /// and that turn lands.
    ///
    /// Guard. The base tells nobody at all.
    ///
    /// Kills: a debt that a landed turn does not end, and a notice about a turn that landed.
    #[test]
    fn a_turn_that_lands_ends_the_debt() {
        let world = World::new("owed-turn-lands");
        world.cannot_confirm_a_turn(LEAD);
        world.types(COLEAD);
        let mut watch = Watch::begin(&world, "owed-turn-lands");
        watch.cycles(3);
        world.got(LEAD, TURN, 1);
        world.ignores_enter(LEAD, false);
        world.clears(LEAD);
        let config = fs::read_to_string(&world.rig.config).expect("SETUP: the config");
        let config = config + "[prompt]\ninstructions = \"Count the crates twice.\"\n";
        fs::write(&world.rig.config, config).expect("SETUP: newer instructions");
        watch.cycles(3);
        world.got(LEAD, TURN, 2);
        let read = world.rig.received(A, LEAD);
        assert_eq!(read.len(), 1, "SETUP: the second turn lands: {read:?}");
        world.clears(COLEAD);
        watch.cycles(4);
        let told = world.hears(COLEAD);
        assert!(told.is_empty(), "the lead has its instructions: {told:?}");
    }
}

/// D4: the worker died.
mod dead {
    use super::*;

    /// The worker dies while the box of its spawner holds a draft.
    fn dies_behind_a_draft(tag: &str) -> (World, Watch) {
        let world = World::new(tag);
        world.was_spawned_by(LEAD, now() - 600);
        world.types(LEAD);
        let watch = Watch::start(&world, &format!("{tag}-a"));
        world.rig.tmux(&["kill-pane", "-t", &world.kid]);
        (world, watch)
    }

    /// RED on the base: it gives the notice up after three refusals, and each of them is a row.
    ///
    /// Kills: a notice that ends after a number of refusals, one that is pasted again after it landed,
    /// and a journal that grows with each refused try.
    #[test]
    fn the_spawner_hears_of_it_after_any_number_of_refusals_and_once() {
        let (world, mut watch) = dies_behind_a_draft("owed-dead");
        world.is_refused(&mut watch, LEAD, &[DEAD]);
        world.clears(LEAD);
        watch.cycles(3);
        world.got(LEAD, DEAD, 1);
        watch.cycles(3);
        world.got(LEAD, DEAD, 1);
    }

    /// Guard. The base starts its three tries again in each watchdog.
    ///
    /// Kills: a debt that only the memory of one watchdog holds, and a second notice by the next one.
    #[test]
    fn a_new_watchdog_keeps_the_debt_and_pays_it_once() {
        let (world, mut watch) = dies_behind_a_draft("owed-dead-again");
        watch.cycles(4);
        watch.stop();
        let mut watch = Watch::start(&world, "owed-dead-again-b");
        world.clears(LEAD);
        watch.cycles(3);
        world.got(LEAD, DEAD, 1);
        watch.stop();
        let mut watch = Watch::start(&world, "owed-dead-again-c");
        watch.cycles(3);
        world.got(LEAD, DEAD, 1);
    }

    /// The first try may wait for a free box, and a stop that cuts it says so (`upgcut_spec`). Each later
    /// one would cost the other seats that time again, so none of them waits, also after a restart.
    ///
    /// RED on `c48790083`: no try waits.
    ///
    /// Kills: a repeated try that waits, and a watchdog that forgets the refusal of the one before it.
    #[test]
    fn only_the_first_try_waits_for_a_free_box() {
        const NOTICE: &str = "dead-notice";
        let world = World::new("owed-dead-waits");
        world.was_spawned_by(LEAD, now() - 600);
        world.scripts_send(&[NOTICE], REFUSES);
        let mut watch = Watch::start(&world, "owed-dead-waits-a");
        world.rig.tmux(&["kill-pane", "-t", &world.kid]);
        watch.cycles(4);
        watch.stop();
        let first = world.waits(NOTICE).len();
        let mut watch = Watch::start(&world, "owed-dead-waits-b");
        watch.cycles(3);
        let (waits, journal) = (world.waits(NOTICE), world.journal());
        let both = first > 1 && waits.len() > first;
        assert!(both, "SETUP: tries of both: {waits:?}\n{journal}");
        assert_ne!(waits[0], "0", "the first one waits: {waits:?}");
        let is_zero = |wait: &String| wait == "0";
        assert!(waits[1..].iter().all(is_zero), "no other one: {waits:?}");
    }

    /// The pane of the spawner carries no name for some cycles, so ae finds nobody to tell. Nothing was
    /// pasted, and ae knows it.
    ///
    /// RED on the base: it takes that try for an uncertain one, and the spawner never hears of it.
    ///
    /// Kills: a debt that ends with a try that reached no pane, and a journal that grows with each such
    /// try.
    #[test]
    fn a_spawner_that_ae_does_not_find_for_a_while_is_told_later() {
        let world = World::new("owed-dead-lost");
        world.was_spawned_by(COLEAD, now() - 600);
        let mut watch = Watch::start(&world, "owed-dead-lost-a");
        let spawner = world.pane(COLEAD);
        let name = ["set-option", "-p", "-u", "-t", spawner, "@ae_agent"];
        world.rig.tmux(&name);
        world.rig.tmux(&["kill-pane", "-t", &world.kid]);
        watch.cycles(2);
        let before = world.events().len();
        watch.cycles(4);
        world.got(COLEAD, DEAD, 0);
        let (rows, journal) = (world.events().len(), world.journal());
        assert_eq!(rows, before, "no row for a repeated try: {journal}");
        let name = ["set-option", "-p", "-t", spawner, "@ae_agent", COLEAD];
        world.rig.tmux(&name);
        watch.cycles(3);
        world.got(COLEAD, DEAD, 1);
        watch.cycles(3);
        world.got(COLEAD, DEAD, 1);
    }

    /// Guard. The base starts over when it sees the seat live again.
    ///
    /// Kills: a debt that outlives its reason.
    #[test]
    fn a_worker_that_lives_again_is_not_told_as_dead() {
        let (mut world, mut watch) = dies_behind_a_draft("owed-dead-back");
        watch.cycles(2);
        world.starts_the_kid_again();
        watch.cycles(2);
        world.clears(LEAD);
        watch.cycles(4);
        world.got(LEAD, DEAD, 0);
    }

    /// The box of the spawner takes the paste and ignores the Enter, so nobody knows whether the
    /// spawner reads the notice. The next watchdog sees the same.
    fn stays_uncertain(tag: &str) -> World {
        let world = World::new(tag);
        world.was_spawned_by(LEAD, now() - 600);
        world.ignores_enter(LEAD, true);
        let mut watch = Watch::start(&world, &format!("{tag}-a"));
        world.rig.tmux(&["kill-pane", "-t", &world.kid]);
        watch.cycles(4);
        watch.stop();
        let mut watch = Watch::start(&world, &format!("{tag}-b"));
        watch.cycles(3);
        watch.stop();
        world
    }

    /// Guard. The base counts such a notice as told.
    ///
    /// Kills: a retry that pastes the notice a second time, on top of the first one.
    #[test]
    fn an_uncertain_notice_is_not_pasted_again() {
        let world = stays_uncertain("owed-unsure");
        world.got(LEAD, DEAD, 1);
        let taken = world.rig.received(A, LEAD);
        assert!(taken.is_empty(), "SETUP: nothing was submitted: {taken:?}");
    }

    /// RED on the base: its brief says nothing about the notice.
    ///
    /// Kills: silence about a notice that perhaps nobody read.
    #[test]
    fn the_brief_calls_an_uncertain_notice_uncertain() {
        let world = stays_uncertain("owed-unsure-brief");
        let brief = world.brief().to_lowercase();
        // The brief breaks a long entry into rows, so the words are judged and not the rows.
        let words: Vec<&str> = brief.split_whitespace().collect();
        let near = |at: usize| &words[at.saturating_sub(20)..words.len().min(at + 20)];
        let is_named = |at: usize| near(at).iter().any(|word| word.contains(KID));
        let mut told = (0..words.len()).filter(|&at| words[at].contains("uncertain"));
        assert!(told.any(is_named), "an uncertain notice about kid: {brief}");
    }
}

/// D3: ae gave a brief up.
mod brief {
    use super::*;

    /// RED on the base: it writes the event and tells nobody.
    ///
    /// Kills: silence, a notice for the lead when somebody else is the spawner, one without the worker
    /// or the kept brief, and one more for each cycle or each watchdog.
    #[test]
    fn the_spawner_of_a_brief_that_ae_gave_up_is_told_once() {
        let world = World::new("owed-brief");
        world.keeps_an_old_brief_of(COLEAD);
        let mut watch = Watch::start(&world, "owed-brief-a");
        watch.cycles(4);
        assert_eq!(world.gave_up(KID), 1, "the event: {}", world.journal());
        world.got(COLEAD, KEPT, 1);
        let said = world.pasted(COLEAD, KEPT);
        let rest = said[0].replace(KEPT, "");
        assert!(rest.contains(KID), "it names the worker: {said:?}");
        world.got(LEAD, KEPT, 0);
        watch.stop();
        let mut watch = Watch::start(&world, "owed-brief-b");
        watch.cycles(3);
        world.got(COLEAD, KEPT, 1);
        assert_eq!(world.gave_up(KID), 1, "one event: {}", world.journal());
    }

    /// RED on the base: it tells nobody.
    ///
    /// Kills: a notice that ends with a number of refusals or with its watchdog, and a journal that
    /// grows with each refused try.
    #[test]
    fn a_notice_behind_a_draft_stays_owed_until_it_lands() {
        let world = World::new("owed-brief-held");
        world.keeps_an_old_brief_of(LEAD);
        world.types(LEAD);
        let mut watch = Watch::start(&world, "owed-brief-held-a");
        world.is_refused(&mut watch, LEAD, &[KEPT]);
        watch.stop();
        let mut watch = Watch::start(&world, "owed-brief-held-b");
        watch.cycles(1);
        world.clears(LEAD);
        watch.cycles(3);
        world.got(LEAD, KEPT, 1);
        watch.cycles(3);
        world.got(LEAD, KEPT, 1);
        assert_eq!(world.gave_up(KID), 1, "one event: {}", world.journal());
    }

    /// RED on the base: it removes the record first, and the append that failed is lost.
    ///
    /// Kills: a brief that disappears without the event that `spawn` promises.
    #[test]
    fn an_event_that_could_not_be_written_comes_later() {
        let world = World::new("owed-brief-lost");
        world.keeps_an_old_brief_of(LEAD);
        let journal = world.rig.dir(SESSION).join("events.jsonl");
        let mode = |bits: u32| {
            fs::set_permissions(&journal, fs::Permissions::from_mode(bits))
                .expect("SETUP: the mode of the journal");
        };
        mode(0o444);
        let mut watch = Watch::start(&world, "owed-brief-lost");
        watch.cycles(2);
        assert_eq!(world.gave_up(KID), 0, "SETUP: a journal that takes no row");
        mode(0o644);
        watch.cycles(4);
        assert_eq!(world.gave_up(KID), 1, "one event: {}", world.journal());
        let told = world.pasted(LEAD, KEPT);
        assert!(told.len() < 2, "not told twice: {told:?}");
    }

    /// A question stands on the screen of the new seat, so `spawn` cannot hand the brief over. It says
    /// that ae retries for 30 minutes and that an event is the signal to act. Then the 30 minutes are
    /// over.
    ///
    /// RED on the base: the event comes, but the spawner is not told.
    ///
    /// Kills: a changed promise of `spawn`, and a real record whose spawner the notice does not find.
    #[test]
    fn the_event_that_spawn_promises_comes_and_the_spawner_hears_of_it() {
        let world = World::new("owed-spawn");
        let screen = world.rig.scratch.join("spawned.screen");
        fs::write(screen, QUESTION).expect("SETUP: a question on the screen");
        let words = ["fresh", "--using", "fake", "--", ORDER];
        let lead = Some(world.lead.as_str());
        let (code, _, said) = world.rig.helper(SESSION, "spawn", &words, lead);
        assert_eq!(code, Some(1), "SETUP: a spawn without its brief: {said}");
        for promise in ["RECORDED", "within 30 minutes", "brief-gave-up event"] {
            assert!(said.contains(promise), "spawn says {promise:?}: {said}");
        }

        let dir = world.rig.dir(SESSION);
        let helpers = dir.display();
        let (_, next) = said
            .split_once(&format!("{helpers}/retire fresh --drop-owed "))
            .unwrap_or_else(|| panic!("{said}"));
        assert!(
            next.contains(&format!("{helpers}/spawn fresh --using ")),
            "{said}"
        );
        let meta = fs::read_to_string(dir.join("meta")).expect("SETUP: the meta");
        let mut seats = meta.lines().filter_map(|row| row.strip_prefix("seat."));
        let slot = seats.find_map(|row| row.strip_suffix("=fresh"));
        let slot = slot.expect("SETUP: the slot of the new seat");
        let record = ae::brief_retry::read(&dir, slot).and_then(Result::ok);
        let record = record.expect("SETUP: the record of the brief");
        fs::remove_file(ae::brief_retry::path(&dir, slot)).expect("SETUP: no record");
        let created = now() - 31 * 60;
        ae::brief_retry::publish(&dir, &Record { created, ..record }).expect("SETUP: an old one");
        let mut watch = Watch::start(&world, "owed-spawn");
        watch.cycles(4);
        assert_eq!(world.gave_up("fresh"), 1, "{}", world.journal());
        world.got(LEAD, "undelivered.fresh.txt", 1);
    }

    /// The worker is dead and its brief is given up, and a draft holds both notices up at first. The
    /// proven orchestrator runs beside the session.
    ///
    /// Guard. The base sends neither notice to the phone.
    ///
    /// Kills: a notice for a spawner that also rings the owner.
    #[test]
    fn no_notice_for_a_spawner_goes_to_the_phone() {
        let world = World::new("owed-phone");
        let role = world.with_a_role();
        world.keeps_an_old_brief_of(LEAD);
        world.types(LEAD);
        let mut watch = Watch::start(&world, "owed-phone");
        world.rig.tmux(&["kill-pane", "-t", &world.kid]);
        watch.cycles(4);
        world.clears(LEAD);
        watch.cycles(4);
        for dir in [role, world.rig.dir(SESSION)] {
            let phone = phone_gets(&dir, KID);
            assert!(phone.is_empty(), "{}: {phone:?}", dir.display());
        }
    }
}

/// D2: the account of a seat runs low.
mod quota {
    use super::*;

    /// The harness session of the seat on the account. The receipt of a request needs a real one.
    const HARNESS: &str = "11111111-1111-4111-8111-111111111111";
    /// The request and the advisory.
    const BOTH: [&str; 2] = [ASK_ACTION, ADVICE_ACTION];
    /// How many seconds a test waits until a reading is too old for the base, or until a reset is over.
    const WAIT: i64 = 30;

    impl World {
        /// `seat` runs on an account, and ae reads its quota in each cycle.
        pub(super) fn runs_on_an_account(&self, seat: &str) {
            let home = self.rig.scratch.canonicalize();
            let home = home.expect("SETUP: the home of the account");
            let home = home.display().to_string();
            self.records("quota", "on");
            self.records("quota_every_secs", "1");
            let (slot, _) = place(seat);
            self.records(&format!("config_home.{slot}"), &home);
            self.records(&format!("harness_session.{slot}"), HARNESS);
            let config = "[profiles]\nfake = claude\n[workspace]\nquota = on\n";
            fs::write(&self.rig.config, config).expect("SETUP: the config");
        }

        /// At `at` the client read that `used` percent are used and that the window resets at `reset`.
        pub(super) fn reads(&self, used: u8, at: i64, reset: i64) {
            let (millis, reset) = (at * 1_000, Timestamp::from_epoch(reset));
            let limit = format!(
                r#"{{"kind":"session","group":"session","percent":{used},"resets_at":"{reset}","scope":null}}"#
            );
            let cache = format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{millis},"utilization":{{"limits":[{limit}]}}}}}}"#
            );
            let file = self.rig.scratch.join(".claude.json");
            fs::write(file, cache + "\n").expect("SETUP: the reading of the client");
        }

        /// From now on `send` is a script. It writes each call down, and while the file `busy` stands
        /// it answers a call with one of the `actions` for the lead with `answer`.
        pub(super) fn scripts_send(&self, actions: &[&str], answer: &str) {
            self.scripts_send_to(&[LEAD], actions, answer);
        }

        /// The same for each of the `seats`.
        pub(super) fn scripts_send_to(&self, seats: &[&str], actions: &[&str], answer: &str) {
            let dir = self.rig.dir(SESSION);
            let send = dir.join("send");
            // A write would follow the link into the shared core.
            fs::remove_file(&send).expect("SETUP: the link of the helper");
            let calls = seats.iter().flat_map(|seat| {
                actions
                    .iter()
                    .map(move |action| format!("'{action} {seat}'"))
            });
            let calls = calls.collect::<Vec<_>>().join("|");
            let script = format!(
                "#!/bin/sh\ndir=\"$(dirname \"$0\")\"\ncall=\"${{_AE_EVENT_ACTION:-none}} $1\"\n\
                 echo \"$call\" >> \"$dir/tries\"\n\
                 echo \"$call ${{AE_SEND_DEFER_SEC-unset}}\" >> \"$dir/waits\"\n\
                 [ -f \"$dir/busy\" ] || exit 0\n\
                 case \"$call\" in\n{calls}) {answer} ;;\nesac\n"
            );
            fs::write(&send, script).expect("SETUP: the script");
            fs::set_permissions(&send, fs::Permissions::from_mode(0o755))
                .expect("SETUP: an executable script");
            crate::warm::script(&send);
            fs::write(dir.join("busy"), "").expect("SETUP: a busy box");
        }

        /// How often the watchdog tried to send `action` to the lead.
        fn tries(&self, action: &str) -> usize {
            self.tries_to(LEAD, action)
        }

        /// The same for any `seat`.
        pub(super) fn tries_to(&self, seat: &str, action: &str) -> usize {
            let tries = fs::read_to_string(self.rig.dir(SESSION).join("tries")).unwrap_or_default();
            let call = format!("{action} {seat}");
            tries.lines().filter(|row| *row == call).count()
        }

        /// How many seconds each try to send `action` to the lead could wait for a free box.
        pub(super) fn waits(&self, action: &str) -> Vec<String> {
            let waits = fs::read_to_string(self.rig.dir(SESSION).join("waits")).unwrap_or_default();
            let call = format!("{action} {LEAD} ");
            waits
                .lines()
                .filter_map(|row| row.strip_prefix(call.as_str()))
                .map(str::to_owned)
                .collect()
        }

        /// The box of the lead is free, so the script takes each message.
        fn frees_the_script(&self) {
            let busy = self.rig.dir(SESSION).join("busy");
            fs::remove_file(busy).expect("SETUP: a free box");
        }

        /// How many rows of the journal tell `seat` something about the quota, or that it was refused.
        fn quota_rows(&self, seat: &str) -> usize {
            let rows = self.events();
            rows.iter()
                .filter(|row| row.target.as_deref() == Some(seat))
                .filter(|row| {
                    let said = row.summary.as_deref().unwrap_or_default();
                    row.action.contains("quota") || said.contains("quota")
                })
                .count()
        }

        /// How many rows say that a message with `action` ended without a delivery.
        fn ends(&self, action: &str) -> usize {
            let ends = ["dropped", "cancelled"].map(|end| format!("{action}-{end}"));
            let rows = self.events();
            rows.iter().filter(|row| ends.contains(&row.action)).count()
        }
    }

    /// The account of `seat` fell to 15 percent while the box of `seat` holds a draft. The watchdog had
    /// two cycles since then. The window resets in two hours.
    fn runs_low_behind_a_draft(tag: &str, seat: &str) -> (World, Watch) {
        runs_low_until(tag, seat, now() + 7_200)
    }

    /// The same for a window that resets at `reset`.
    fn runs_low_until(tag: &str, seat: &str, reset: i64) -> (World, Watch) {
        let world = World::new(tag);
        world.runs_on_an_account(seat);
        let at = now() - 300;
        world.reads(70, at, reset);
        world.types(seat);
        let mut watch = Watch::start(&world, &format!("{tag}-a"));
        world.reads(85, at + 60, reset);
        watch.cycles(2);
        let refused = world.quota_rows(seat);
        assert!(refused > 0, "SETUP: a refusal: {}", world.journal());
        (world, watch)
    }

    /// RED on the base: it gives both up after two refusals.
    ///
    /// Kills: a message that ends with a number of refusals, one that comes twice, and a journal that
    /// grows with each refused try.
    #[test]
    fn a_request_and_an_advisory_land_once_when_the_box_is_free() {
        let (world, mut watch) = runs_low_behind_a_draft("owed-quota", LEAD);
        world.got(COLEAD, ADVICE, 1);
        world.is_refused(&mut watch, LEAD, &[ASK, ADVICE]);
        world.clears(LEAD);
        watch.cycles(4);
        for about in [ASK, ADVICE] {
            world.got(LEAD, about, 1);
        }
        watch.cycles(3);
        for about in [ASK, ADVICE] {
            world.got(LEAD, about, 1);
        }
        world.got(COLEAD, ADVICE, 1);
        for action in BOTH {
            let ends = world.ends(action);
            assert_eq!(ends, 0, "{action} landed: {}", world.journal());
        }
    }

    /// RED on the base: the next watchdog asks for the checkpoint again, but it has forgotten the
    /// advisory.
    ///
    /// Before each new watchdog the client reads the window once more, and its reset has moved by a
    /// second. Codex does that. It is still the same window.
    ///
    /// RED on `a17e708f0`: the second watchdog takes it for a new window. The journal gets a second
    /// refusal of the request, the advisory is forgotten, and the third watchdog asks for the
    /// checkpoint again.
    ///
    /// Kills: a debt that only the memory of one watchdog holds, a message that each watchdog sends
    /// again, and a debt that depends on the second in which a window resets.
    #[test]
    fn a_new_watchdog_keeps_both_debts_and_pays_them_once() {
        let reset = now() + 7_200;
        let (world, watch) = runs_low_until("owed-quota-again", LEAD, reset);
        watch.stop();
        let refused = world.rows("delivery-abandoned");
        for (channel, used, age, moved) in [
            ("owed-quota-again-b", 86, 180, 1),
            ("owed-quota-again-c", 87, 100, 0),
        ] {
            world.reads(used, now() - age, reset + moved);
            let mut watch = Watch::start(&world, channel);
            let (rows, journal) = (world.rows("delivery-abandoned"), world.journal());
            assert_eq!(rows, refused, "no second refusal: {journal}");
            world.clears(LEAD);
            watch.cycles(4);
            for about in [ASK, ADVICE] {
                world.got(LEAD, about, 1);
            }
            world.got(COLEAD, ADVICE, 1);
            watch.stop();
        }
    }

    /// RED on the base: after two refusals there is no try any more.
    ///
    /// Kills: tries that end while the refusals are retryable, two tries in one cycle, and a try after
    /// the one that landed.
    #[test]
    fn a_cycle_has_one_try_at_most_and_the_first_free_box_ends_them() {
        for action in BOTH {
            let world = World::new(&format!("tries-{action}"));
            world.runs_on_an_account(LEAD);
            world.scripts_send(&[action], REFUSES);
            let (at, reset) = (now() - 300, now() + 7_200);
            world.reads(70, at, reset);
            let mut watch = Watch::start(&world, action);
            world.reads(85, at + 60, reset);
            for _ in 0..6 {
                let before = world.tries(action);
                watch.cycles(1);
                let more = world.tries(action) - before;
                assert!(more < 2, "{action}: {more} tries in one cycle");
            }
            let tries = world.tries(action);
            assert!(tries > 0, "SETUP: {action}: {}", world.journal());
            world.frees_the_script();
            watch.cycles(4);
            let landed = world.tries(action);
            assert_eq!(landed, tries + 1, "{action}: one try lands, no more");
        }
    }

    /// RED on the base: after two refusals there is no try any more, and each try may wait.
    ///
    /// Kills: a repeated try that waits for the box. In a real session that is up to 30 seconds for each
    /// owed message, and no other seat is watched in that time.
    #[test]
    fn a_repeated_try_does_not_wait_for_a_free_box() {
        for action in BOTH {
            let world = World::new(&format!("waits-{action}"));
            world.runs_on_an_account(LEAD);
            world.scripts_send(&[action], REFUSES);
            let (at, reset) = (now() - 300, now() + 7_200);
            world.reads(70, at, reset);
            let mut watch = Watch::start(&world, action);
            world.reads(85, at + 60, reset);
            watch.cycles(6);
            let waits = world.waits(action);
            let journal = world.journal();
            assert!(waits.len() > 2, "{action}: {waits:?}\n{journal}");
            let is_zero = |wait: &String| wait == "0";
            assert!(waits[1..].iter().all(is_zero), "{action}: {waits:?}");
        }
    }

    /// Guard. The base never repeats a try without a clear answer.
    ///
    /// Kills: a second paste of a message that perhaps stands in the box.
    #[test]
    fn a_try_without_a_clear_answer_is_not_repeated() {
        for action in BOTH {
            let world = World::new(&format!("unsure-{action}"));
            world.runs_on_an_account(LEAD);
            world.scripts_send(&[action], UNSURE);
            let (at, reset) = (now() - 300, now() + 7_200);
            world.reads(70, at, reset);
            let mut watch = Watch::start(&world, action);
            world.reads(85, at + 60, reset);
            watch.cycles(5);
            assert_eq!(world.tries(action), 1, "{action}: {}", world.journal());
        }
    }

    /// The account of the lead fell to 15 percent. That reading was `age` seconds old and its window had
    /// `left` seconds until the reset when ae saw it. The box of the lead has refused both messages since
    /// then, `WAIT` seconds are over, and the client has read nothing new.
    fn owes_both_for_a_while(tag: &str, age: i64, left: i64) -> (World, Watch) {
        let world = World::new(tag);
        world.runs_on_an_account(LEAD);
        world.scripts_send(&BOTH, REFUSES);
        let mut watch = Watch::start(&world, tag);
        let start = now();
        for (used, at) in [(70, start - age - 1), (85, start - age)] {
            world.reads(used, at, start + left);
            watch.cycles(1);
        }
        watch.cycles(1);
        for action in BOTH {
            let tries = world.tries(action);
            assert!(tries > 0, "SETUP: {action}: {}", world.journal());
        }
        world.until("SETUP: the time passes", || now() > start + WAIT);
        (world, watch)
    }

    /// The reading was almost an hour old when both messages were booked, and now it is older. The window
    /// has not reset.
    ///
    /// RED on the base: it gives both up after two refusals. It would also drop them now, because it ends
    /// a message whose reading is older than 60 minutes and takes a window with such a reading for a
    /// silent one. A box can hold a draft for longer than that.
    ///
    /// Kills: an age of the reading that ends a debt, in the look at the debt or in the look at the
    /// readings.
    #[test]
    fn a_request_outlives_an_old_reading() {
        let (world, mut watch) = owes_both_for_a_while("owed-old", 3_600 - WAIT, 7_200);
        watch.cycles(2);
        let before = BOTH.map(|action| world.tries(action));
        world.frees_the_script();
        watch.cycles(4);
        for (action, tries) in BOTH.into_iter().zip(before) {
            let (landed, ends) = (world.tries(action), world.ends(action));
            assert_eq!(landed, tries + 1, "{action} lands: {}", world.journal());
            assert_eq!(ends, 0, "{action} has no other end: {}", world.journal());
        }
    }

    /// The time of the reset is over. Only the old reading of that window stands in the file.
    ///
    /// Guard. The base has given both up by then, with one row each.
    ///
    /// Kills: a message about a window that is over, because an old reading keeps its debt, and a debt
    /// without a row for its end.
    #[test]
    fn both_end_with_one_row_when_the_time_of_the_reset_is_over() {
        let (world, mut watch) = owes_both_for_a_while("owed-over", 60, WAIT);
        // The time is over and no cycle has run since, so these counts hold only earlier tries.
        for action in BOTH {
            let ends = world.ends(action);
            assert_eq!(ends, 0, "SETUP: {action} is open: {}", world.journal());
        }
        let before = BOTH.map(|action| world.tries(action));
        watch.cycles(2);
        world.frees_the_script();
        watch.cycles(4);
        for (action, tries) in BOTH.into_iter().zip(before) {
            let (now_tried, ends) = (world.tries(action), world.ends(action));
            assert_eq!(now_tried, tries, "{action} is over: {}", world.journal());
            assert_eq!(ends, 1, "{action} has one end: {}", world.journal());
        }
    }

    /// The client reads a new window with 3 percent used while the box still holds the draft.
    ///
    /// Guard. The base has given the request up by then, with one row.
    ///
    /// Kills: a request about a window that has reset, and a debt without a row for its end.
    #[test]
    fn a_request_ends_with_one_row_when_the_window_has_reset() {
        let (world, mut watch) = runs_low_behind_a_draft("owed-reset", LEAD);
        world.reads(3, now() - 100, now() + 18_000);
        watch.cycles(3);
        assert_eq!(world.ends(ASK_ACTION), 1, "one end: {}", world.journal());
        world.clears(LEAD);
        watch.cycles(4);
        world.got(LEAD, ASK, 0);
        world.got(LEAD, "85%", 0);
        assert_eq!(world.ends(ASK_ACTION), 1, "one end: {}", world.journal());
    }

    /// The new window is low too when the client reads it, so the level does not change. Before that the
    /// client read the old window once more, and its reset had moved by a second. Codex does that.
    ///
    /// RED on `13b0cb1f2`: both messages stay owed, with the numbers of the old window.
    ///
    /// Kills: an end that needs a change of the level, an end for a small move of the reset, a request
    /// with the numbers of a window that is over, and a seat that nobody asks about the new window.
    #[test]
    fn a_new_window_that_is_low_too_replaces_the_request() {
        let reset = now() + 7_200;
        let (world, mut watch) = runs_low_until("owed-refill", LEAD, reset);
        let told = |world: &World| {
            let ends = BOTH.map(|action| world.ends(action));
            (world.rows("delivery-abandoned"), ends)
        };
        let before = told(&world);
        world.reads(86, now() - 180, reset + 1);
        watch.cycles(3);
        let journal = world.journal();
        assert_eq!(told(&world), before, "the same window: {journal}");
        world.reads(90, now() - 100, now() + 18_000);
        watch.cycles(3);
        for action in BOTH {
            let (ends, journal) = (world.ends(action), world.journal());
            assert_eq!(ends, 1, "{action} has one end: {journal}");
        }
        world.clears(LEAD);
        watch.cycles(4);
        world.got(LEAD, ASK, 1);
        world.got(LEAD, "85%", 0);
        let asked = world.pasted(LEAD, ASK);
        assert!(asked[0].contains("90%"), "the new window: {asked:?}");
    }

    /// The seat retires while its box holds the draft.
    ///
    /// Guard. The base has given the request up by then, with one row.
    ///
    /// Kills: a request that stays owed to a seat that is gone, and one that goes to somebody else.
    #[test]
    fn a_request_ends_with_one_row_when_its_seat_is_gone() {
        let (world, mut watch) = runs_low_behind_a_draft("owed-gone", KID);
        let retired = world
            .rig
            .helper(SESSION, "retire", &[KID], Some(&world.lead));
        assert_eq!(retired.0, Some(0), "SETUP: the seat retires: {retired:?}");
        watch.cycles(3);
        assert_eq!(world.ends(ASK_ACTION), 1, "one end: {}", world.journal());
        let rows = world.rows("quota");
        watch.cycles(3);
        let more = world.rows("quota");
        assert_eq!(more, rows, "it is over: {}", world.journal());
        for seat in [LEAD, COLEAD, KID] {
            world.got(seat, ASK, 0);
        }
    }
}

mod limittold160 {
    use super::*;

    const ROW: &str = "  ⎿  You've hit your session limit · resets ";
    const SECRET: &str = "DO_NOT_FORWARD";

    fn show(world: &World, seat: &str, body: &str, sign: &str) {
        world.client_shows(seat, "fresh", body, sign);
    }

    fn limited(world: &World, seat: &str) {
        show(world, seat, &format!("{ROW}unknown {SECRET}"), SECRET);
    }

    fn count(world: &World, action: &str) -> usize {
        let rows = world.events();
        rows.iter().filter(|row| row.action == action).count()
    }

    #[test]
    fn only_a_newer_turn_clears_the_mark_and_a_new_refusal_sets_it_again() {
        let codex = "■ You’ve hit your usage limit.";
        for (tag, row, echo, answer) in [
            ("ltcl", ROW, "❯ try again", "⏺ READY"),
            ("ltcx", codex, "› try again", "• READY"),
        ] {
            let world = World::new(tag);
            if tag == "ltcx" {
                world.records("agent_bin.spawned.0", "codex");
                show(&world, KID, &format!("{row}\n\n{answer}"), "READY");
            } else {
                limited(&world, KID);
            }
            let mut watch = Watch::start(&world, tag);
            watch.cycles(2);
            assert_eq!(count(&world, "limit"), 1, "{}", world.journal());
            let expected = if tag == "ltcx" {
                "You've hit"
            } else {
                "limit - resets"
            };
            assert!(world.rows(expected) > 0, "{}", world.journal());
            if tag == "ltcx" {
                let noise = format!("{row}\n\n›garbage\n{answer}\n› Explain this codebase");
                show(&world, KID, &noise, "garbage");
                watch.cycles(2);
                assert_eq!(count(&world, "alert-cleared"), 0, "{}", world.journal());
            }
            let (tail, extra) = if tag == "ltcx" {
                ("\n› Explain this codebase", "")
            } else {
                (
                    "",
                    "\n⏺ Usage limit reached\n❯ /status\n  ⎿  Status dialog dismissed",
                )
            };
            let echo = format!("{row}unknown\n\n{echo}{extra}");
            show(&world, KID, &format!("{echo}{tail}"), "try again");
            watch.cycles(2);
            assert_eq!(count(&world, "alert-cleared"), 0, "{}", world.journal());
            let answered = format!("{echo}\n{answer}{tail}");
            show(&world, KID, &answered, "READY");
            watch.cycles(2);
            assert_eq!(count(&world, "alert-cleared"), 1, "{}", world.journal());
            show(&world, KID, &format!("{answered}\n{row}refused"), "refused");
            watch.cycles(2);
            assert_eq!(count(&world, "limit"), 2, "{}", world.journal());
        }
    }

    fn lines(world: &World) -> Vec<String> {
        world
            .events()
            .into_iter()
            .filter(|row| row.actor == "watchdog" && row.action == "chat")
            .filter_map(|row| row.summary)
            .filter(|line| line.contains("usage limit"))
            .collect()
    }

    fn owner(world: &World) -> String {
        let [line]: [String; 1] = lines(world).try_into().expect("exactly one owner line");
        line
    }

    fn local_epoch(world: &World, at: i64) -> i64 {
        let zone = world
            .rig
            .tmux(&["display-message", "-p", "-t", &world.lead, "%z"]);
        let offset = ae::watchdog::schedwake::zone_offset(Some(&zone)).expect("fixture zone");
        at + offset
    }

    fn clock(world: &World, at: i64) -> String {
        let minute = local_epoch(world, at).rem_euclid(86_400) / 60;
        format!("{:02}:{:02}", minute / 60, minute % 60)
    }

    fn screen_time(world: &World, at: i64) -> String {
        let local = clock(world, at);
        let hour: u8 = local[..2].parse().expect("fixture hour");
        let suffix = if hour < 12 { "am" } else { "pm" };
        format!("{}{}{suffix}", (hour + 11) % 12 + 1, &local[2..])
    }

    #[test]
    fn onevoice164_the_orchestrator_stays_but_a_worker_in_another_pool_still_needs_a_line() {
        let world = World::new("ltsame");
        world.records("meta_agent", "true");
        world.records("sweep_sec", "0");
        let ts = Timestamp::from_epoch(now() - 150);
        for seat in [LEAD, KID] {
            limited(&world, seat);
            let slot = place(seat).0;
            world.rig.append(SESSION, &format!(
                r#"{{"ts":"{ts}","actor":"watchdog","action":"limit","target":"{seat}","target_slot":"{slot}","target_session":"{SESSION}"}}"#
            ));
        }
        world.rig.append(SESSION, &format!(
            r#"{{"ts":"{ts}","actor":"watchdog","action":"chat","ref":"{ts}","summary":"auto reseat: orchestrator stays: lead not moved: no candidate"}}"#
        ));
        let mut watch = Watch::start(&world, "lt-same");
        watch.cycles(3);
        assert_eq!(count(&world, "limit"), 2, "{}", world.journal());
        let line = owner(&world);
        assert!(
            line.contains("kid stands") && !line.contains("lead stands"),
            "{line}"
        );
    }

    #[test]
    fn one_owner_line_per_pool_survives_restart_and_a_late_reading() {
        let world = World::new("ltpool");
        for seat in [KID, COLEAD, LEAD] {
            world.runs_on_an_account(seat);
            if seat != LEAD {
                limited(&world, seat);
            }
        }
        let mut watch = Watch::start(&world, "lt-pool");
        watch.cycles(3);
        assert_eq!(count(&world, "limit"), 2, "{}", world.journal());
        let line = owner(&world);
        let names = "colead, kid";
        let action = "send a message after the reset, or ae reseat.";
        assert_eq!(
            line,
            format!(
                "@{SESSION}: {names} stand at the Claude 5 h usage limit, reset time unknown. You must act for {names}: {action}"
            )
        );
        assert_eq!(count(&world, "limit-reset"), 0);
        let reset = now() + 7_200;
        world.types(LEAD);
        world.reads(100, now() - 10, reset);
        watch.cycles(3);
        limited(&world, LEAD);
        watch.cycles(2);
        watch.stop();
        let mut again = Watch::start(&world, "lt-pool-again");
        again.cycles(2);
        assert_eq!(owner(&world), line);
        assert_eq!(count(&world, "limit-reset"), 3, "{}", world.journal());
        assert_eq!(world.rows(&format!("{reset}:300")), 3);
    }

    #[test]
    fn a_quota_clock_beats_screen_text_and_only_a_real_wake_is_promised() {
        let world = World::new("ltclock");
        world.runs_on_an_account(KID);
        world.types(KID);
        let reset = now() + 7_200;
        world.reads(100, now() - 30, reset);
        let other = screen_time(&world, reset + 3_600);
        show(&world, KID, &format!("{ROW}{other} {SECRET}"), SECRET);
        let mut watch = Watch::start(&world, "lt-clock");
        watch.cycles(3);
        let line = owner(&world);
        assert!(
            line.contains(&clock(&world, reset)) && line.contains("wakes kid"),
            "{line}"
        );
        assert!(!line.contains(SECRET), "{line}");
        assert!(!line.contains("must act"), "{line}");
        assert_eq!(count(&world, "limit-reset"), 1);
    }

    #[test]
    fn one_pool_can_hold_a_client_that_continues_and_a_peer_that_needs_ae() {
        let world = World::new("ltmixed");
        world.runs_on_an_account(KID);
        world.runs_on_an_account(COLEAD);
        world.reads(100, now() - 10, now() + 7_200);
        world.types(KID);
        limited(&world, KID);
        let armed = include_str!(
            "../fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        world.client_shows(COLEAD, "screen", armed, "Continuing automatically");
        let mut watch = Watch::start(&world, "lt-mixed");
        watch.cycles(3);
        let line = owner(&world);
        assert!(
            line.contains("colead: the client continues by itself."),
            "{line}"
        );
        assert!(line.contains("ae wakes kid after the reset."), "{line}");
        assert!(!line.contains("must act"), "{line}");
    }

    #[test]
    fn only_a_near_screen_clock_counts_and_it_cannot_arm_a_wake() {
        for (tag, seconds, known) in [("ltnear", 7_200, true), ("ltfar", 19_800, false)] {
            let world = World::new(tag);
            let reset = now() + seconds;
            let at = clock(&world, reset);
            let row = format!("{ROW}{}", screen_time(&world, reset));
            show(&world, KID, &row, "resets");
            let mut watch = Watch::start(&world, tag);
            watch.cycles(2);
            let line = owner(&world);
            assert!(line.contains("must act"), "{line}");
            assert!(line.contains(if known { &at } else { "unknown" }), "{line}");
            assert!(!line.contains("wakes"), "{line}");
            assert_eq!(count(&world, "limit-reset"), usize::from(known));
            if known {
                let key = format!("{}:300", reset / 60 * 60);
                assert_eq!(world.rows(&key), 1, "{}", world.journal());
                show(&world, KID, "⏺ FREE", "FREE");
                watch.cycles(2);
                let later = reset + 3_600;
                let next = format!("{ROW}{}", screen_time(&world, later));
                show(&world, KID, &next, "resets");
                watch.cycles(2);
                assert_eq!(lines(&world).len(), 2, "{}", world.journal());
                assert_eq!(count(&world, "limit-reset"), 2);
            }
        }
    }

    #[test]
    fn separate_pools_get_separate_lines_and_no_wake_for_a_week() {
        let world = World::new("ltweek");
        world.runs_on_an_account(KID);
        world.reads(100, now() - 10, now() + 172_800);
        let path = world.rig.scratch.join(".claude.json");
        world.types(KID);
        let body = fs::read_to_string(&path).expect("cache");
        fs::write(path, body.replace("session", "weekly_all")).expect("weekly");
        show(&world, KID, &ROW.replace("session", "weekly"), "weekly");
        limited(&world, COLEAD);
        let mut watch = Watch::start(&world, "lt-week");
        watch.cycles(3);
        let lines = lines(&world);
        assert_eq!(lines.len(), 2, "{}", world.journal());
        let week = lines
            .iter()
            .find(|line| line.contains("weekly"))
            .expect("weekly");
        assert!(week.contains(KID) && week.contains("must act"), "{week}");
        assert!(!week.contains("wakes"));
        assert_eq!(world.rows(":10080"), 1);
    }

    #[test]
    fn a_late_clock_binds_only_the_window_that_first_lacked_it() {
        let world = World::new("ltbind");
        let id = "ae-20261230T100000Z-01020308";
        open(&world, LEAD, "ask", id);
        limited(&world, KID);
        let mut watch = Watch::start(&world, "lt-bind");
        watch.cycles(3);
        assert!(owner(&world).contains("unknown"));
        world.got(LEAD, id, 1);
        let reset = now() + 3_600;
        let first = format!("{ROW}{}", screen_time(&world, reset));
        show(&world, KID, &first, "resets");
        watch.cycles(2);
        assert_eq!(count(&world, "limit-reset"), 1, "{}", world.journal());
        assert!(owner(&world).contains("unknown"));
        world.got(LEAD, id, 1);
        show(&world, KID, "⏺ FREE", "FREE");
        watch.cycles(2);
        assert_eq!(count(&world, "alert-cleared"), 1, "{}", world.journal());
        let later = reset + 7_200;
        let second = format!("{ROW}{}", screen_time(&world, later));
        show(&world, KID, &second, "resets");
        watch.cycles(3);
        assert_eq!(lines(&world).len(), 2, "{}", world.journal());
        world.got(LEAD, id, 2);
        assert!(world.pasted(LEAD, id)[1].contains(&clock(&world, later)));
    }

    #[test]
    fn two_resets_on_one_account_keep_their_own_seats_and_times() {
        let world = World::new("ltsplit");
        let id = "ae-20261230T100000Z-01020309";
        open(&world, LEAD, "ask", id);
        let early = now() + 3_600;
        let seats = [(KID, early), (COLEAD, early + 7_200)];
        for (seat, at) in seats {
            world.runs_on_an_account(seat);
            let row = format!("{ROW}{}", screen_time(&world, at));
            show(&world, seat, &row, "resets");
        }
        let mut watch = Watch::start(&world, "lt-split");
        watch.cycles(3);
        let lines = lines(&world);
        assert_eq!(lines.len(), 2, "{}", world.journal());
        for (seat, at) in seats {
            let reset = clock(&world, at);
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains(seat) && line.contains(&reset)),
                "{lines:?}"
            );
        }
        world.got(LEAD, id, 1);
        let turn = &world.pasted(LEAD, id)[0];
        assert!(
            turn.contains(&clock(&world, early)) && !turn.contains(COLEAD),
            "{turn}"
        );
    }

    #[test]
    fn a_shared_unknown_reset_covers_only_the_first_clock_learned() {
        let world = World::new("ltshared");
        let id = "ae-20261230T100000Z-01020310";
        open(&world, LEAD, "ask", id);
        for seat in [COLEAD, KID] {
            world.runs_on_an_account(seat);
            limited(&world, seat);
        }
        let mut watch = Watch::start(&world, "lt-shared");
        watch.cycles(3);
        let first = owner(&world);
        assert!(
            first.contains("colead, kid") && first.contains("unknown"),
            "{first}"
        );
        world.got(LEAD, id, 1);
        let early = now() + 3_600;
        let late = early + 7_200;
        for (seat, at) in [(COLEAD, early), (KID, late)] {
            let time = screen_time(&world, at);
            show(&world, seat, &format!("{ROW}{time}"), &time);
            watch.cycles(3);
            if seat == COLEAD {
                assert_eq!(owner(&world), first);
                world.got(LEAD, id, 1);
            }
        }
        assert_eq!(count(&world, "limit-reset"), 2, "{}", world.journal());
        let lines = lines(&world);
        assert_eq!(lines.len(), 2, "{}", world.journal());
        let reset = clock(&world, late);
        assert!(
            lines[1].contains(KID) && !lines[1].contains(COLEAD) && lines[1].contains(&reset),
            "{lines:?}"
        );
        world.got(LEAD, id, 2);
        assert!(world.pasted(LEAD, id)[1].contains(&reset));
    }

    #[test]
    fn a_codex_date_can_prove_the_reset_without_naming_a_window() {
        for (tag, extra, known) in [("ltdate", 300, true), ("ltfar", 1200, false)] {
            let world = World::new(tag);
            world.records("agent_bin.spawned.0", "codex");
            let id = "ae-20261230T100000Z-01020311";
            open(&world, LEAD, "ask", id);
            let at = (now() + 7 * 86_400 + extra) / 60 * 60;
            let local = Timestamp::from_epoch(local_epoch(&world, at)).to_string();
            let number: usize = local[5..7].parse().expect("month");
            let month = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec"
                .split_whitespace()
                .nth(number - 1)
                .expect("month name");
            let day: u8 = local[8..10].parse().expect("day");
            let suffix = match day {
                1 | 21 | 31 => "st",
                2 | 22 => "nd",
                3 | 23 => "rd",
                _ => "th",
            };
            let time = screen_time(&world, at).to_ascii_uppercase();
            let (hour, half) = time.split_at(time.len() - 2);
            let year = &local[..4];
            let row = format!(
                "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more\ncredits or try again at {month} {day}{suffix}, {year} {hour} {half}."
            );
            let when = if known {
                format!("{month} {day} {}", clock(&world, at))
            } else {
                "time unknown".to_owned()
            };
            codex_notice(&world, tag, &row, id, &when, known.then_some(at));
        }
    }

    #[test]
    fn a_codex_clock_without_a_date_tells_the_owner_and_the_waiter_the_local_time() {
        let world = World::new("ltclock");
        world.records("agent_bin.spawned.0", "codex");
        let id = "ae-20261230T100000Z-01020311";
        open(&world, LEAD, "ask", id);
        let now = now();
        // Leave room for the watch to start even just before midnight.
        let ahead = local_epoch(&world, now).rem_euclid(86_400) < 85_200;
        let at = (now + 600) / 60 * 60;
        let time = if ahead {
            screen_time(&world, at).to_ascii_uppercase()
        } else {
            "12:00AM".to_owned()
        };
        let (hour, half) = time.split_at(time.len() - 2);
        let row = format!(
            "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more\ncredits or try again at {hour} {half}."
        );
        let when = if ahead {
            clock(&world, at)
        } else {
            "time unknown".to_owned()
        };
        codex_notice(&world, "ltclock", &row, id, &when, ahead.then_some(at));
    }

    fn codex_notice(
        world: &World,
        tag: &str,
        row: &str,
        id: &str,
        when: &str,
        reset_at: Option<i64>,
    ) {
        show(world, KID, row, "try again at");
        let mut watch = Watch::start(world, tag);
        watch.cycles(3);
        let words = format!("Codex usage limit, reset {when}.");
        assert!(owner(world).contains(&words), "{}", world.journal());
        world.got(LEAD, id, 1);
        assert!(
            world.pasted(LEAD, id)[0].contains(&words),
            "{}",
            world.journal()
        );
        let events = world.events();
        let reset = events.iter().find(|row| row.action == "limit-reset");
        let epoch = reset_at.map(|at| at.to_string());
        assert_eq!(
            reset.and_then(|row| row.reference.as_deref()),
            epoch.as_deref()
        );
        if let Some(at) = reset_at {
            assert_eq!(world.rows(&format!("/0/{at}")), 2, "{}", world.journal());
        }
    }

    fn open(world: &World, actor: &str, action: &str, id: &str) {
        let (slot, _) = place(actor);
        let (target, _) = place(KID);
        let ts = Timestamp::now();
        world.rig.append(SESSION, &format!(
            r#"{{"ts":"{ts}","actor":"{actor}","actor_slot":"{slot}","actor_session":"{SESSION}","actor_session_id":"{A}","action":"{action}","target":"{KID}","target_slot":"{target}","target_session":"{SESSION}","target_session_id":"{A}","ref":"{id}","summary":"private task"}}"#
        ));
    }

    #[test]
    fn the_waiter_gets_one_turn_for_two_requests_even_across_a_restart() {
        let world = World::new("ltasks");
        let ask = "ae-20261230T100000Z-01020304";
        let review = "review-20261230T101000Z-01020305";
        let closed = "ae-20261230T100000Z-01020307";
        open(&world, LEAD, "ask", closed);
        world.rig.append(SESSION, &format!(
            r#"{{"ts":"{}","actor":"kid","actor_slot":"spawned.0","actor_session":"{SESSION}","action":"reply","target":"lead","target_slot":"main","target_session":"{SESSION}","ref":"{closed}"}}"#, Timestamp::now()));
        open(&world, LEAD, "ask", ask);
        open(&world, LEAD, "review", review);
        limited(&world, KID);
        let mut watch = Watch::start(&world, "lt-asks");
        watch.cycles(3);
        watch.stop();
        let mut again = Watch::start(&world, "lt-asks-b");
        again.cycles(2);
        let texts = world.pasted(LEAD, "ae reseat");
        assert_eq!(texts.len(), 1, "{}", world.journal());
        let action = format!("ae reseat {SESSION} {KID} --using <profile>");
        let words = format!(
            "{KID} stopped at its Claude 5 h usage limit, reset time unknown. Waiting on it: {ask}, {review}. {action} can move it."
        );
        assert!(texts[0].contains(&words), "{texts:?}");
        for hidden in [closed, SECRET, "private task"] {
            assert!(!texts[0].contains(hidden), "{texts:?}");
        }
        assert_eq!(count(&world, "limit-waiting"), 1);
        world.got(COLEAD, "ae reseat", 0);
    }

    #[test]
    fn the_limited_waiter_hears_only_after_its_own_turn_recovers() {
        let world = World::new("ltlater");
        let id = "ae-20261230T100000Z-01020306";
        open(&world, COLEAD, "assign", id);
        limited(&world, COLEAD);
        limited(&world, KID);
        let mut watch = Watch::start(&world, "lt-later");
        watch.cycles(3);
        world.got(COLEAD, "ae reseat", 0);
        show(&world, COLEAD, "⏺ FREE", "FREE");
        watch.cycles(4);
        assert_eq!(count(&world, "alert-cleared"), 1, "{}", world.journal());
        world.got(COLEAD, id, 1);
    }

    #[test]
    fn the_latched_lead_gets_neither_quota_turn_but_the_peer_still_hears() {
        let world = World::new("ltquota");
        world.runs_on_an_account(LEAD);
        let at = now() - 300;
        let reset = now() + 7_200;
        world.reads(70, at, reset);
        let mut watch = Watch::start(&world, "lt-quota");
        limited(&world, LEAD);
        watch.cycles(2);
        assert_eq!(count(&world, "limit"), 1);
        world.reads(100, at + 60, reset);
        watch.cycles(3);
        watch.stop();
        let mut again = Watch::start(&world, "lt-quota-b");
        again.cycles(2);
        world.got(COLEAD, ADVICE, 1);
        world.got(LEAD, ADVICE, 0);
        world.got(LEAD, ASK, 0);
    }

    #[test]
    fn the_checkpoint_at_a_hundred_does_not_predict_exhaustion() {
        let world = World::new("ltfull");
        world.runs_on_an_account(LEAD);
        let at = now() - 300;
        let reset = now() + 7_200;
        world.reads(70, at, reset);
        let mut watch = Watch::start(&world, "lt-full");
        world.reads(100, at + 60, reset);
        watch.cycles(3);
        world.got(LEAD, ASK, 1);
        let turns = world.pasted(LEAD, ASK);
        assert!(
            !turns[0].contains("before this pool can run out"),
            "{turns:?}"
        );
    }
}

/// D6: an alert that no message reaches the seat.
mod unreachable {
    use super::*;
    use ae::harness_state::{IdleCarry, decode_idle, encode_idle};
    use ae::wait_on::{Target, moved};
    use ae::watchdog::{DoneProgress, WaitProgress, WaitState, done_progress, wait_progress};

    const OCCUPIED: &str = "target stayed busy (composer occupied)";
    const PROMPT: &str = "target stayed busy (human-only prompt on the pane)";
    const UNREADABLE: &str = "target stayed busy (composer unreadable)";
    /// What a nudge says that was pasted and that nobody saw submitted.
    const UNCONFIRMED: &str = "[unconfirmed] idle 10m";
    /// What the watchdog says to a seat that does nothing.
    const REMINDER: &str = "Continue working";
    /// The measured screen of a Claude Code that had no turn since its start.
    const STARTED: &str =
        include_str!("../fixtures/harness-state/claude-voice-startup-effort-2.1.332-120x40.txt");
    /// What each alert says that three refused messages of the watchdog caused.
    const BOOKED: &str = "3 undelivered attempts";
    /// What each alert says about a seat that did nothing after its reminders.
    const IGNORED: &str = "max nudges reached";
    /// What the watchdog writes when a shell is left in the place of the tool.
    const DIED: &str = "agent process dead";
    /// How the journal names the first question to a seat that waits.
    const WAITS: &str = "waiting-agent confirmation 1/2";
    /// What each seat of [`World::is_asked_in_vain`] declared, and the seat that its wait names.
    const SAID: [(&str, &str, &str); 3] = [
        (LEAD, "waiting-agent", ""),
        (KID, "waiting-agent", COLEAD),
        (COLEAD, "done", ""),
    ];
    /// The messages that ae owes these seats, each with words of its text.
    const OWED: [(&str, &str); 4] = [
        (LEAD, "Wait check"),
        (COLEAD, "Done was declared"),
        (KID, "colead declared done"),
        (KID, "Wait check"),
    ];

    /// Two counts for each of [`SEATS`].
    type Counts = fn(&World) -> [(usize, usize); 3];

    /// A row at `at` in the journal: `actor` did `action` to `seat`. Without a `reference` it has no
    /// `ref`.
    fn row(at: i64, actor: &str, action: &str, seat: &str, reference: &str, said: &str) -> String {
        let (ts, (slot, _)) = (Timestamp::from_epoch(at), place(seat));
        let about = if reference.is_empty() {
            String::new()
        } else {
            format!(r#""ref":"{reference}","#)
        };
        format!(
            r#"{{"ts":"{ts}","actor":"{actor}","actor_session":"{SESSION}","action":"{action}","target":"{seat}","target_slot":"{slot}","target_session":"{SESSION}","target_session_id":"{A}",{about}"summary":"{said}"}}"#
        )
    }

    /// A row at `at` in the journal: `seat` itself did `action`, and `about` is its `ref`. A wait can name
    /// the seat `on` that it waits for.
    fn own(at: i64, seat: &str, action: &str, about: &str, on: &str) -> String {
        let (ts, (slot, _)) = (Timestamp::from_epoch(at), place(seat));
        let on = if on.is_empty() {
            String::new()
        } else {
            format!(r#","wait_on":"{on}""#)
        };
        format!(
            r#"{{"ts":"{ts}","actor":"{seat}","actor_slot":"{slot}","actor_session":"{SESSION}","actor_session_id":"{A}","action":"{action}","ref":"{about}","summary":"the next part of the plan"{on}}}"#
        )
    }

    /// Each way in which the alert of `seat` can end an hour after it was booked, with its rows.
    fn ends_of(seat: &str) -> [(&'static str, Vec<String>); 7] {
        let at = now() - 79_200;
        let (_, state, on) = SAID
            .into_iter()
            .find(|(name, ..)| *name == seat)
            .expect("SETUP: what the seat declared");
        let again = own(at + 60, seat, "state", state, on);
        let (asks, words) = if state == "done" {
            ("done-challenge", "confirmation 1/2")
        } else {
            ("wait-challenge", WAITS)
        };
        let question = row(at, "watchdog", asks, seat, place(seat).1, words);
        let landed = |actor, action, said| vec![row(at, actor, action, seat, "", said)];
        let clears = |why: &str| {
            let said = format!("reachable again — {why}");
            vec![row(at, "watchdog", "alert-cleared", seat, "", &said)]
        };
        [
            (
                "a message of a peer landed",
                landed("scout", "send", "the build is green"),
            ),
            (
                "a message of ae landed",
                landed("watchdog", "nudge", "idle 10m"),
            ),
            (
                "it answered a question that landed",
                vec![question, again.clone()],
            ),
            ("it wrote a memo", vec![own(at, seat, "memo", "plan", "")]),
            ("it declared the same again", vec![again]),
            ("its tool started again", clears("new tool start")),
            ("its box was free", clears(FREE_AGAIN)),
        ]
    }

    /// How many refused tries the journal still counts for each message of [`OWED`], in that order.
    fn refusals(events: &[Event]) -> [u32; 4] {
        let now = Timestamp::now();
        let asked = |seat: &str| {
            let (slot, launch) = place(seat);
            let state = WaitState::WaitingAgent;
            let progress = wait_progress(
                events,
                SESSION,
                slot,
                seat,
                Some(launch),
                now,
                300,
                2,
                state,
            );
            let WaitProgress::ChallengeDue { attempts, .. } = progress else {
                panic!("SETUP: ae owes {seat} a question: {progress:?}");
            };
            attempts
        };
        let (slot, launch) = place(COLEAD);
        let progress = done_progress(events, SESSION, slot, COLEAD, Some(launch), now, 300, 2);
        let DoneProgress::ChallengeDue { attempts, .. } = progress else {
            panic!("SETUP: ae owes {COLEAD} a question: {progress:?}");
        };
        let seats = SEATS.map(|(name, slot, _)| (slot, name, name));
        let target = Target::parse(COLEAD, SESSION).expect("SETUP: the target of the worker");
        let waiter = (place(KID).0, KID, KID);
        let news =
            moved(events, SESSION, waiter, &target, &seats).expect("SETUP: the target moved");
        [asked(LEAD), attempts, news.attempts, asked(KID)]
    }

    /// The same after `rows` came to the journal.
    fn refusals_after(journal: &[Event], rows: &[String]) -> [u32; 4] {
        let added = rows
            .iter()
            .map(|row| Event::parse_line(row).expect("SETUP: the row of an end"));
        let events: Vec<Event> = journal.iter().cloned().chain(added).collect();
        refusals(&events)
    }

    /// Whether `said` holds `name` as a word of its own.
    fn names(said: &str, name: &str) -> bool {
        let mut words = said.split(|at: char| !at.is_alphanumeric());
        words.any(|word| word == name)
    }

    impl World {
        /// `seat` said `working` a day ago. An hour later three nudges of the watchdog failed, each with
        /// a row of `action` that says `said`, and the watchdog booked the alert. Since then nobody
        /// has written to the seat.
        fn is_unreachable_since_a_day(&self, seat: &str, action: &str, said: &str) {
            self.is_unreachable_behind(seat, (action, "", said), &[]);
        }

        /// The same with a reference on the three messages. Between the last one and the alert a draft
        /// refused `notices` of ae. Each is its reference and its words.
        fn is_unreachable_behind(
            &self,
            seat: &str,
            (action, about, said): (&str, &str, &str),
            notices: &[(&str, &str)],
        ) {
            self.declared(seat, "working", "");
            self.failed_three_times(seat, (action, about, said), notices);
        }

        /// `seat` declared `state` a day ago. A wait can name the seat `on` that it waits for.
        fn declared(&self, seat: &str, state: &str, on: &str) {
            let said = own(now() - 86_400, seat, "state", state, on);
            self.rig.append(SESSION, &said);
        }

        /// `seat` declared the wait `state` a day ago. Later ae asked about it, and nobody answered.
        fn ignores_a_question(&self, seat: &str, state: &str) {
            self.declared(seat, state, "");
            let (at, launch) = (now() - 80_000, place(seat).1);
            let said = format!("{state} confirmation 1/2");
            let asked = row(at, "watchdog", "wait-challenge", seat, launch, &said);
            self.rig.append(SESSION, &asked);
        }

        /// Each seat said yesterday what it does: the lead waits, the worker waits for the colead, and the
        /// colead is done. A draft then refused each message of ae about that three times, and ae booked
        /// the three alerts. ae owes the worker two of them: the news about the colead, and the question
        /// about its wait.
        fn is_asked_in_vain(&self) {
            self.records("idle_nudge_secs", "300");
            for (seat, state, on) in SAID {
                self.declared(seat, state, on);
            }
            let question = [(place(KID).1, WAITS); 3];
            for (seat, about, words, others) in [
                (LEAD, place(LEAD).1, WAITS, &question[..0]),
                (COLEAD, place(COLEAD).1, "confirmation 1/2", &question[..0]),
                (KID, "1", "target done", &question[..]),
            ] {
                let said = format!("refused: {OCCUPIED}; {words}");
                self.failed_three_times(seat, ("delivery-abandoned", about, said.as_str()), others);
            }
            assert_eq!(self.rows(BOOKED), 3, "SETUP: {}", self.journal());
        }

        /// The watchdog `name` brings each message of [`OWED`] to its seat, and it calls for the owner about
        /// none of [`SEATS`].
        #[track_caller]
        fn gets_each_question(&self, name: &str) {
            let before = SEATS.map(|(seat, ..)| self.calls(seat));
            let mut watch = Watch::start(self, name);
            self.hears_each_question(&mut watch, before);
        }

        /// The same for a watchdog that runs. The calls for the owner stay as they were `before`.
        #[track_caller]
        fn hears_each_question(&self, watch: &mut Watch, before: [usize; 3]) {
            let reached = || OWED.map(|(seat, words)| !self.pasted(seat, words).is_empty());
            for _ in 0..12 {
                if reached() != [true; 4] {
                    watch.cycles(1);
                    std::thread::sleep(POLL * 8);
                }
            }
            watch.cycles(2);
            let after = (reached(), SEATS.map(|(seat, ..)| self.calls(seat)));
            assert_eq!(after, ([true; 4], before), "{}", self.journal());
        }

        /// How often ae called for the owner because no message reaches `seat`.
        fn calls(&self, seat: &str) -> usize {
            self.alerts(seat, BOOKED).len()
        }

        /// The alerts of `seat` with the words `about`, and all of them for no words. Each is the start of the
        /// tool that the row names.
        fn alerts(&self, seat: &str, about: &str) -> Vec<Option<String>> {
            let rows = self.events().into_iter();
            rows.filter(|row| row.action == "alert" && row.target.as_deref() == Some(seat))
                .filter(|row| row.summary.as_deref().unwrap_or_default().contains(about))
                .map(|row| row.reference)
                .collect()
        }

        /// No watchdog has booked the alert of `seat` yet.
        fn has_no_alert_yet(&self, seat: &str) {
            let about = format!(r#""target":"{seat}""#);
            let is_booked = |row: &str| row.contains(BOOKED) && row.contains(&about);
            let journal = self.journal();
            let others = journal.split_inclusive('\n').filter(|row| !is_booked(row));
            let file = self.rig.dir(SESSION).join("events.jsonl");
            fs::write(file, others.collect::<String>()).expect("SETUP: no alert is booked yet");
        }

        /// For each of [`SEATS`]: how many messages of ae were refused, and how often it called for the owner.
        /// The real `send` writes a row for each refusal, and a script writes each call down.
        fn in_vain(&self) -> [(usize, usize); 3] {
            let events = self.events();
            SEATS.map(|(seat, ..)| {
                let refused = events
                    .iter()
                    .filter(|row| row.action == "delivery-abandoned")
                    .filter(|row| row.target.as_deref() == Some(seat))
                    .count();
                (refused + self.tries_to(seat, "nudge"), self.calls(seat))
            })
        }

        /// How many messages of ae to `seat` with the reference `about` were refused.
        fn refused(&self, seat: &str, about: &str) -> usize {
            let rows = self.events().into_iter();
            rows.filter(|row| row.action == "delivery-abandoned")
                .filter(|row| row.target.as_deref() == Some(seat))
                .filter(|row| row.reference.as_deref() == Some(about))
                .count()
        }

        /// For each of [`SEATS`]: how many reminders arrived, and how often ae called for the owner because the
        /// seat did nothing after them.
        fn reminded(&self) -> [(usize, usize); 3] {
            self.reminders(IGNORED)
        }

        /// The same for each reminder that ae tried to send, and for each call about the seat.
        fn told(&self) -> [(usize, usize); 3] {
            self.reminders("")
        }

        /// The reminders to each of [`SEATS`], and the calls with the words `about`. A script writes each
        /// reminder down.
        fn reminders(&self, about: &str) -> [(usize, usize); 3] {
            SEATS.map(|(seat, ..)| {
                let calls = self.alerts(seat, about).len();
                (self.tries_to(seat, "nudge"), calls)
            })
        }

        /// The watchdog runs until `counts` says `wanted`.
        #[track_caller]
        fn steps_to(&self, watch: &mut Watch, counts: Counts, wanted: [(usize, usize); 3]) {
            for _ in 0..20 {
                if counts(self) != wanted {
                    watch.cycles(1);
                    std::thread::sleep(POLL * 8);
                }
            }
            assert_eq!(counts(self), wanted, "{}", self.journal());
        }

        /// The same, and then nothing more happens for longer than a second.
        #[track_caller]
        fn settles_at(&self, watch: &mut Watch, counts: Counts, wanted: [(usize, usize); 3]) {
            self.steps_to(watch, counts, wanted);
            for _ in 0..6 {
                watch.cycles(1);
                std::thread::sleep(POLL * 8);
            }
            assert_eq!(counts(self), wanted, "no more: {}", self.journal());
        }

        /// The watchdog runs until [`World::in_vain`] says `wanted`.
        #[track_caller]
        fn runs_until(&self, watch: &mut Watch, wanted: [(usize, usize); 3]) {
            self.steps_to(watch, Self::in_vain, wanted);
        }

        /// The same, and then nothing more happens.
        #[track_caller]
        fn comes_to(&self, watch: &mut Watch, wanted: [(usize, usize); 3]) {
            self.settles_at(watch, Self::in_vain, wanted);
        }

        /// The watchdog runs until a row of the journal holds the words `about`.
        #[track_caller]
        fn writes(&self, watch: &mut Watch, about: &str) {
            for _ in 0..8 {
                if self.rows(about) == 0 {
                    watch.cycles(1);
                    std::thread::sleep(POLL * 8);
                }
            }
            assert_ne!(self.rows(about), 0, "SETUP: {}", self.journal());
        }

        /// A watchdog called for the owner at `at`, because `seat` did nothing after its reminders.
        fn ignored_its_reminders(&self, seat: &str, at: i64) {
            let said = format!("{IGNORED} (idle 10m), needs attention");
            let booked = row(at, "watchdog", "alert", seat, "", &said);
            self.rig.append(SESSION, &booked);
        }

        /// ae reminds a seat that is idle for a second, and `send` is a script that takes each reminder at once.
        fn takes_reminders(&self) {
            self.records("idle_nudge_secs", "1");
            self.scripts_send_to(&SEATS.map(|(seat, ..)| seat), &["nudge"], "exit 0");
        }

        /// ae reminds a seat that is idle for a second, and `send` is a script that refuses each reminder at
        /// once. ae knows the start of the worker alone.
        fn refuses_reminders(&self) {
            self.records("idle_nudge_secs", "1");
            self.starts_as_the_tool(KID);
            self.scripts_send_to(&SEATS.map(|(seat, ..)| seat), &["nudge"], REFUSES);
        }

        /// A peer reaches the lead, and the colead writes a memo.
        fn hears_of_the_leads(&self) {
            for sign in [
                row(now(), "scout", "send", LEAD, "", "the build is green"),
                own(now(), COLEAD, "memo", "plan", ""),
            ] {
                self.rig.append(SESSION, &sign);
            }
        }

        /// What the pane of each of [`SEATS`] keeps for the next watchdog.
        fn carried(&self) -> [Option<IdleCarry>; 3] {
            SEATS.map(|(seat, ..)| {
                let pane = self.pane(seat);
                let ask = ["display-message", "-p", "-t", pane, "#{@ae_observed}"];
                decode_idle(self.rig.tmux(&ask).trim())
            })
        }

        /// How many refused reminders the pane of each of [`SEATS`] names for the next watchdog.
        fn hands_on(&self) -> [Option<u32>; 3] {
            let count = |carry: IdleCarry| carry.undelivered;
            self.carried().map(|carry| carry.map(count))
        }

        /// The session stopped and starts again, so the meta names a new start. Each client is a new process,
        /// and ae knows the start of the worker alone. The launches keep their names. ae also writes a row
        /// about the conversation of a start, but only if it can, so this world has none.
        fn restarts(&self) {
            self.records("started", &now().to_string());
            for seat in [LEAD, COLEAD] {
                self.rig
                    .tmux(&["respawn-pane", "-k", "-t", self.pane(seat)]);
                self.widens(seat);
            }
            self.starts_as_the_tool(KID);
        }

        /// How often the watchdog failed to reach `seat`, called for the owner or took that back.
        fn failures(&self, seat: &str) -> usize {
            let rows = self.events().into_iter();
            rows.filter(|row| row.target.as_deref() == Some(seat))
                .filter(|row| row.action == "delivery-abandoned" || row.action.starts_with("alert"))
                .count()
        }

        /// The three failed messages, the `notices` and the alert of [`World::is_unreachable_behind`].
        fn failed_three_times(
            &self,
            seat: &str,
            (action, about, said): (&str, &str, &str),
            notices: &[(&str, &str)],
        ) {
            let (day, (_, launch)) = (now() - 86_400, place(seat));
            for try_ in 1..=3 {
                let at = day + 3_600 + try_ * 60;
                let failed = row(at, "watchdog", action, seat, about, said);
                self.rig.append(SESSION, &failed);
            }
            for (reference, words) in notices {
                let said = format!("refused: {OCCUPIED}; {words}");
                let at = day + 3_790;
                let refused = row(at, "watchdog", "delivery-abandoned", seat, reference, &said);
                self.rig.append(SESSION, &refused);
            }
            let alert = "nudge unreachable/occupied — 3 undelivered attempts (idle 10m)";
            let start = self.start_of(seat, launch);
            let booked = row(day + 3_800, "watchdog", "alert", seat, &start, alert);
            self.rig.append(SESSION, &booked);
        }

        /// Three messages of the lead to the worker were refused in ten minutes yesterday, and the
        /// watchdog booked the seat-level alert. No message reached the worker since then.
        fn is_unreachable_for_peers(&self, clause: &str) {
            let (day, (slot, _)) = (now() - 86_400, place(KID));
            self.records(&format!("launch_id.{slot}"), LAUNCH);
            let start = self.start_of(KID, LAUNCH);
            let begun = format!("{start} - pending");
            let begun = row(day, "watchdog", "conversation-new", KID, &begun, "started");
            self.rig.append(SESSION, &begun);
            for try_ in 1..=3 {
                let (at, said) = (day + try_ * 60, format!("refused: {clause}; send: status?"));
                let refused = row(at, LEAD, "delivery-abandoned", KID, LAUNCH, &said);
                self.rig.append(SESSION, &refused);
            }
            let alert = format!(
                "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that \
                 landed; newest: {clause}"
            );
            let booked = row(day + 300, "watchdog", "alert", KID, &start, &alert);
            self.rig.append(SESSION, &booked);
        }

        /// `ae brief` says that `seat` needs the owner.
        fn needs_the_owner(&self, seat: &str) -> bool {
            let brief = self.brief();
            let (_, needs) = brief.split_once("  needs you:").expect("the needs");
            let rows = needs.lines().skip(1);
            let mut rows = rows.take_while(|row| row.starts_with("    "));
            rows.any(|row| row.split_whitespace().next() == Some(seat))
        }

        /// The client of `seat` had no turn since its start, and its screen shows a notice that nobody
        /// measured. So ae reads no state from it.
        fn had_no_turn(&self, seat: &str) {
            let above = STARTED.lines().take_while(|row| !row.starts_with('─'));
            let above = above.filter(|row| !row.trim().is_empty());
            let above: Vec<&str> = above.chain(["Unrecognized vendor state"]).collect();
            self.client_shows(seat, "fresh", &above.join("\n"), "Claude Code v");
            let read = classify(&self.screen(self.pane(seat)), ToolKind::Claude);
            assert_eq!(read, HarnessState::Unknown, "SETUP: no turn yet");
        }

        /// The client of `seat` draws again with `text` in its file `kind`. Then its screen holds `sign`.
        pub(super) fn client_shows(&self, seat: &str, kind: &str, text: &str, sign: &str) {
            let file = self.rig.receipt(A, seat).with_extension(kind);
            fs::write(file, text).expect("SETUP: what the client shows");
            self.draws(seat, sign);
        }

        /// The box of `seat` is on its screen again, as it was.
        fn shows_its_box(&self, seat: &str) {
            let file = self.rig.receipt(A, seat).with_extension("screen");
            fs::remove_file(file).expect("SETUP: the box is there again");
            self.draws(seat, "fake-model");
        }

        fn draws(&self, seat: &str, sign: &str) {
            let pane = self.pane(seat);
            self.rig.tmux(&["send-keys", "-t", pane, "C-l"]);
            self.until("SETUP: the client draws again", || {
                self.screen(pane).contains(sign)
            });
        }

        /// A program with the name of the tool.
        fn tool(&self) -> PathBuf {
            let place = self.rig.scratch.join("tool");
            let tool = place.join("claude");
            if !tool.exists() {
                fs::create_dir(place).expect("SETUP: a place for the client");
                std::os::unix::fs::symlink("/usr/bin/perl", &tool).expect("SETUP: its name");
            }
            tool
        }

        /// The command of a client of `seat` with the name of the tool, so ae knows the start of it.
        fn tool_of(&self, seat: &str) -> String {
            format!(
                "{} {} {}",
                self.tool().display(),
                self.rig.scratch.join("claude").display(),
                self.rig.receipt(A, seat).display()
            )
        }

        /// The client of `seat` starts again, now with the name of the tool, so ae knows this start.
        fn starts_as_the_tool(&self, seat: &str) {
            let run = format!("exec {}", self.tool_of(seat));
            self.rig
                .tmux(&["respawn-pane", "-k", "-t", self.pane(seat), &run]);
            self.widens(seat);
        }

        /// The tool of `seat` ended. A shell is left in its pane.
        fn loses_its_tool(&self, seat: &str) {
            let shell = ["respawn-pane", "-k", "-t", self.pane(seat), "exec /bin/sh"];
            self.rig.tmux(&shell);
        }

        /// The tool of the worker ended, and the watchdog `name` booked that.
        #[track_caller]
        fn dies_before(&self, name: &str) {
            self.loses_its_tool(KID);
            let mut watch = Watch::start(self, name);
            self.writes(&mut watch, DIED);
            watch.stop();
        }

        /// A person types the command of the tool into that shell, so the tool runs below the shell. ae ends
        /// a death only for such a tool. [`World::starts_as_the_tool`] has no shell above its tool.
        fn starts_in_its_shell(&self, seat: &str) {
            let run = self.tool_of(seat);
            self.rig
                .tmux(&["send-keys", "-t", self.pane(seat), &run, "Enter"]);
            self.widens(seat);
        }

        /// A person starts one more process of the tool in the background of that shell. With two of them ae
        /// cannot tell the start of the tool. This one writes a file when it runs, and it ends with its shell.
        fn runs_a_second_tool(&self, seat: &str) {
            const RUNS: &str = r#"my $shell = getppid; open(my $sign, ">", shift) or die; sleep 1 while getppid == $shell"#;
            let (tool, sign) = (self.tool(), self.rig.scratch.join("second"));
            let run = format!("{} -e '{RUNS}' {} &", tool.display(), sign.display());
            self.rig
                .tmux(&["send-keys", "-t", self.pane(seat), &run, "Enter"]);
            self.until("SETUP: the second process runs", || sign.exists());
        }

        /// The window of the worker moves to `session` with all that runs in it.
        fn moves_the_kid(&self, session: &str) {
            let (pane, target) = (self.pane(KID), format!("{session}:"));
            self.rig
                .tmux(&["move-window", "-d", "-s", pane, "-t", &target]);
        }

        /// The rows of the watchdog that end the alert of `seat` because its box is free.
        fn freed(&self, seat: &str) -> Vec<String> {
            self.events()
                .into_iter()
                .filter(|row| row.actor == "watchdog" && row.target.as_deref() == Some(seat))
                .filter_map(|row| row.summary)
                .filter(|said| said.contains(FREE_AGAIN))
                .collect()
        }
    }

    /// Each seat was blocked for another reason, and each box is empty and idle now. One alert is of the
    /// kind that nudges of the watchdog book, for the lead and for the colead, and one is of the
    /// kind that refused messages of peers book.
    ///
    /// RED on the base: only a delivery or the seat itself ends such an alert.
    ///
    /// Kills: a claim that stands for days because nobody writes to the seat, an end after a single
    /// look, a row for each cycle, a row that speaks of a delivery, and a rule for one kind of alert.
    #[test]
    fn an_alert_after_a_refusal_ends_when_the_box_was_free_for_two_cycles() {
        let world = World::new("free-again");
        let refused = |clause: &str| format!("refused: {clause}; idle 10m");
        for (seat, clause) in [(LEAD, OCCUPIED), (COLEAD, PROMPT)] {
            world.is_unreachable_since_a_day(seat, "delivery-abandoned", &refused(clause));
        }
        world.is_unreachable_for_peers(UNREADABLE);
        for seat in [LEAD, COLEAD, KID] {
            assert!(world.needs_the_owner(seat), "SETUP: {seat} is unreachable");
        }
        let mut watch = Watch::start(&world, "free-again");
        for seat in [LEAD, COLEAD, KID] {
            let freed = world.freed(seat);
            assert!(freed.is_empty(), "one look is not two, {seat}: {freed:?}");
        }
        for cycles in [2, 3] {
            watch.cycles(cycles);
            for seat in [LEAD, COLEAD, KID] {
                let freed = world.freed(seat);
                assert_eq!(freed.len(), 1, "{seat}: {freed:?}\n{}", world.journal());
                assert!(!freed[0].contains("landed"), "no delivery: {freed:?}");
                assert!(!world.needs_the_owner(seat), "{seat}: {}", world.brief());
            }
        }
        for seat in [LEAD, COLEAD, KID] {
            world.got(seat, "", 0);
        }
    }

    /// Another program hides both boxes, so three reminders of the watchdog fail and it books both alerts
    /// itself. The lead had a turn before that, and the colead had none since its start. Then both boxes
    /// are on the screen again, and they are empty.
    ///
    /// RED on `0806fd8d1`, twice. The alert of the colead never ends, because it asks for an idle screen and
    /// a screen before the first turn has no state. The alert of the lead ends, but the count of failed
    /// tries stays at three, so no reminder follows.
    ///
    /// Kills: a seat that nobody reaches for days while its box is empty, and an alert that ends without
    /// one more try.
    #[test]
    fn a_box_that_is_free_again_gets_a_new_reminder_also_before_the_first_turn() {
        const HIDDEN: &str = "fake output\nstill working\n";
        let world = World::new("free-remind");
        world.records("idle_nudge_secs", "1");
        world.holds_instructions();
        world.had_no_turn(COLEAD);
        let pair = [LEAD, COLEAD];
        for seat in pair {
            world.client_shows(seat, "screen", HIDDEN, "still working");
        }
        let mut watch = Watch::paced(&world, "free-remind", "0");
        let alerts = || world.rows("3 undelivered attempts");
        for _ in 0..8 {
            if alerts() < pair.len() {
                watch.cycles(1);
            }
        }
        assert_eq!(alerts(), pair.len(), "SETUP: {}", world.journal());
        for seat in pair {
            world.got(seat, "", 0);
            assert!(world.needs_the_owner(seat), "SETUP: {seat} is unreachable");
            world.shows_its_box(seat);
        }
        let reached = || {
            pair.map(|seat| {
                let reminded = !world.pasted(seat, REMINDER).is_empty();
                (seat, world.freed(seat).len(), reminded)
            })
        };
        let wanted: [(&str, usize, bool); 2] = pair.map(|seat| (seat, 1, true));
        for _ in 0..12 {
            if reached() != wanted {
                watch.cycles(1);
                std::thread::sleep(POLL * 8);
            }
        }
        assert_eq!(reached(), wanted, "{}", world.journal());
    }

    /// ae asked each seat in vain, and no seat had a turn since its start. All boxes are empty now.
    ///
    /// RED on `0806fd8d1`: no such alert ends. RED on `013cb181e` too: each alert ends, but the next cycle
    /// reads the old refusals and books the alert again without a try, and so on.
    ///
    /// Kills: an end of the alert that leaves one of the three counts in the journal at its bound. They
    /// count the refused questions to a seat that waits, those to a seat that is done, and the refused
    /// news that the target of a wait moved.
    #[test]
    fn a_box_that_is_free_again_gets_each_refused_question_once_more() {
        let world = World::new("free-asked");
        world.is_asked_in_vain();
        for seat in [LEAD, COLEAD, KID] {
            world.had_no_turn(seat);
        }
        let reached = || {
            OWED.map(|(seat, words)| {
                let is_told = !world.pasted(seat, words).is_empty();
                (seat, words, world.freed(seat).len(), is_told)
            })
        };
        let wanted: [(&str, &str, usize, bool); 4] =
            OWED.map(|(seat, words)| (seat, words, 1, true));
        let mut watch = Watch::start(&world, "free-asked");
        for _ in 0..12 {
            if reached() != wanted {
                watch.cycles(1);
                std::thread::sleep(POLL * 8);
            }
        }
        assert_eq!(reached(), wanted, "{}", world.journal());
        watch.cycles(4);
        let alerts = world.rows(BOOKED);
        assert_eq!(alerts, 3, "no new refusal: {}", world.journal());
    }

    /// ae asked each seat in vain. Then the alert of one seat ended, in each way in which it can end.
    ///
    /// RED on `aee7ca982`: only the row about a free box ends a count.
    ///
    /// Kills: an end that leaves a count of its seat at the bound, so that the next question starts with
    /// a call for the owner, and an end that changes a count of another seat. The worker waits for the
    /// colead, so a row about the colead must not change what the journal counts for the worker.
    #[test]
    fn each_end_of_an_alert_ends_the_counts_of_its_seat_alone() {
        let world = World::new("ends-each");
        world.is_asked_in_vain();
        let journal = world.events();
        assert_eq!(refusals(&journal), [3; 4], "SETUP: {}", world.journal());
        let mut wrong = Vec::new();
        for (seat, ..) in SAID {
            let wanted: [u32; 4] = OWED.map(|(owner, _)| if owner == seat { 0 } else { 3 });
            for (end, rows) in ends_of(seat) {
                let left = refusals_after(&journal, &rows);
                if left != wanted {
                    wrong.push(format!("{seat}, {end}: {left:?}, not {wanted:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The same rows, but ae has not booked an alert.
    ///
    /// Guard. No alert stands, so nothing ends.
    ///
    /// Kills: a seat whose box refuses each question for days, and whom ae never reports because it
    /// writes a memo between two questions.
    #[test]
    fn a_count_without_an_alert_goes_on() {
        let world = World::new("ends-none");
        world.is_asked_in_vain();
        let mut journal = world.events();
        journal.retain(|row| row.action != "alert");
        for (seat, ..) in SAID {
            for (end, rows) in ends_of(seat) {
                // ae takes back only an alert that it booked.
                if !rows[0].contains("alert-cleared") {
                    let left = refusals_after(&journal, &rows);
                    assert_eq!(left, [3; 4], "{seat}, {end}");
                }
            }
        }
    }

    /// ae asked each seat in vain, and each alert has ended since then: a peer reached the lead, the
    /// colead wrote a memo, and the worker declared its wait again. All boxes are empty now.
    ///
    /// RED on `aee7ca982`: the first cycle reads the old refusals and books each alert again without a
    /// try.
    ///
    /// Kills: a call for the owner about a seat that ae did not try to reach since the last alert ended.
    #[test]
    fn a_seat_whose_alert_ended_is_asked_before_a_new_alert() {
        let world = World::new("ends-asked");
        world.is_asked_in_vain();
        let at = now() - 79_200;
        for end in [
            row(at, "scout", "send", LEAD, "", "the build is green"),
            own(at, COLEAD, "memo", "plan", ""),
            own(at, KID, "state", "waiting-agent", COLEAD),
        ] {
            world.rig.append(SESSION, &end);
        }
        world.gets_each_question("ends-asked");
    }

    /// ae asked each seat in vain, and a watchdog booked each alert with the start of the tool. Then the
    /// tool of each seat started again, and no watchdog has seen that yet. All boxes are empty now.
    ///
    /// RED on `aee7ca982`: one cycle ends each alert and books it again at once, without a try.
    ///
    /// Kills: that call for the owner after the one end of an alert that the watchdog itself finds.
    #[test]
    fn a_tool_that_started_again_is_asked_before_a_new_alert() {
        let world = World::new("ends-start");
        world.is_asked_in_vain();
        for (seat, ..) in SAID {
            world.has_no_alert_yet(seat);
            world.starts_as_the_tool(seat);
        }
        let watch = Watch::start(&world, "ends-start-a");
        for (seat, ..) in SAID {
            let booked = world.alerts(seat, "");
            let start = world.start_of(seat, place(seat).1);
            let journal = world.journal();
            assert_eq!(booked, [Some(start)], "SETUP: a known start: {journal}");
        }
        watch.stop();
        for (seat, ..) in SAID {
            world.starts_as_the_tool(seat);
        }
        world.gets_each_question("ends-start-b");
        let ended = world.rows("new tool start");
        assert_eq!(ended, 3, "control: {}", world.journal());
    }

    /// ae asked the worker in vain, and then its tool died. A watchdog booked the death. A person starts the
    /// tool again in its pane before the next watchdog looks. All boxes are empty.
    ///
    /// RED on `1ce3ae086`: in the cycle that finds the tool back, the death still hides the older alert
    /// (`watchdog_daemon.rs:3435`). So ae books that alert again without a try (`accounting.rs:1842`).
    ///
    /// Kills: that second call for the owner about a seat whose box is empty.
    #[test]
    fn a_tool_that_died_unreachable_is_asked_before_a_new_alert() {
        let world = World::new("ends-dead");
        world.is_asked_in_vain();
        world.dies_before("ends-dead-a");
        world.starts_in_its_shell(KID);
        world.gets_each_question("ends-dead-b");
        let back = world.rows("agent process back");
        assert_eq!(back, 1, "control: {}", world.journal());
    }

    /// The same, but the person starts two processes of the tool in that shell, one of them in the background.
    /// So ae cannot tell the start of the tool, and an unknown start alone ends no alert.
    ///
    /// RED on `81d897898`: in the cycle that finds the tool back, the death still hides the older alert
    /// (`watchdog_daemon.rs:3522`). So ae books that alert again without a try (`accounting.rs:1847`).
    ///
    /// Kills: that second call for the owner, and a repair that asks for another known start.
    #[test]
    fn a_tool_that_is_back_with_an_unknown_start_is_asked_before_a_new_alert() {
        let world = World::new("ends-twin");
        world.is_asked_in_vain();
        world.dies_before("ends-twin-a");
        world.runs_a_second_tool(KID);
        world.starts_in_its_shell(KID);
        world.gets_each_question("ends-twin-b");
        let known = world.rows("new tool start");
        assert_eq!(known, 0, "SETUP: an unknown start: {}", world.journal());
        let back = world.rows("agent process back");
        assert_eq!(back, 1, "control: {}", world.journal());
    }

    /// A draft refuses each question to the worker, and the watchdog books the alert. Then the window of the
    /// worker moves to another session and comes back. The same tool runs in it, and the draft still stands.
    ///
    /// RED on `81d897898`: in the cycle that finds the pane back, the missing pane hides the older alert
    /// (`watchdog_daemon.rs:3522`). So ae books that alert again without a try (`accounting.rs:1847`).
    ///
    /// Kills: that second call for the owner, and a return that ends the alert, so that ae waits for the draft
    /// three more times.
    #[test]
    fn a_pane_that_comes_back_unreachable_makes_no_new_alert() {
        let world = World::new("ends-left");
        world.is_asked_in_vain();
        world.has_no_alert_yet(KID);
        world.loses_its_tool(KID);
        world.starts_in_its_shell(KID);
        world.types(KID);
        let mut watch = Watch::start(&world, "ends-left");
        let ((slot, launch), booked) = (place(KID), world.alerts(KID, ""));
        let of_the_seat = format!("{slot}:{launch}:");
        let is_known = matches!(&booked[..], [Some(start)] if start.starts_with(&of_the_seat));
        assert!(is_known, "SETUP: {booked:?}\n{}", world.journal());
        let elsewhere = ["new-session", "-d", "-s", "elsewhere", "exec sleep 600"];
        world.rig.tmux(&elsewhere);
        for (session, about) in [("elsewhere", "pane missing"), (SESSION, "pane back")] {
            world.moves_the_kid(session);
            world.writes(&mut watch, about);
        }
        watch.cycles(2);
        // ae owes the worker two messages. Each was refused three times before the alert.
        let as_before = [(3, 1), (3, 1), (6, 1)];
        assert_eq!(world.in_vain(), as_before, "{}", world.journal());
        world.clears(KID);
        world.hears_each_question(&mut watch, [1; 3]);
    }

    /// ae cannot remind any seat, so it calls for the owner about each. Then a peer reaches the lead, the
    /// colead writes a memo, and the tool of the worker starts again. No box takes a reminder yet.
    ///
    /// RED on `1ce3ae086`: each alert ends, but the count of refused reminders stays at three. Then
    /// `accounting.rs:782` neither reminds the seat nor calls for the owner.
    ///
    /// Kills: that silence after each end of an alert, a call without three new tries, and tries that go on
    /// after the call.
    #[test]
    fn a_seat_whose_alert_ended_is_reminded_before_a_new_alert() {
        let world = World::new("ends-remind");
        world.refuses_reminders();
        let mut watch = Watch::start(&world, "ends-remind");
        world.comes_to(&mut watch, [(3, 1); 3]);
        world.hears_of_the_leads();
        world.starts_as_the_tool(KID);
        world.comes_to(&mut watch, [(6, 2); 3]);
        let ended = world.rows("new tool start");
        assert_eq!(ended, 1, "control: {}", world.journal());
    }

    /// The same, but a crash ends the watchdog after its three calls, and each alert ends before the next
    /// watchdog starts.
    ///
    /// RED on `1ce3ae086`: the next watchdog reads the count of three from the pane (`accounting.rs:1670`),
    /// and `accounting.rs:782` is silent again.
    ///
    /// Kills: a count that falls only in a watchdog that saw the alert stand.
    #[test]
    fn a_new_watchdog_reminds_a_seat_whose_alert_ended_before_it() {
        let world = World::new("ends-carry");
        world.refuses_reminders();
        let mut watch = Watch::start(&world, "ends-carry-a");
        world.comes_to(&mut watch, [(3, 1); 3]);
        watch.crashes();
        assert_eq!(world.hands_on(), [Some(3); 3], "SETUP: the count stays");
        world.hears_of_the_leads();
        world.starts_as_the_tool(KID);
        let mut watch = Watch::start(&world, "ends-carry-b");
        world.comes_to(&mut watch, [(6, 2); 3]);
    }

    /// Two reminders to each seat were refused, so no alert stands. A crash ends the watchdog, a peer reaches
    /// the lead, and the colead writes a memo. Then the next watchdog goes on.
    ///
    /// Guard. Without an alert nothing ends, and a new watchdog is no new session.
    ///
    /// Kills: a count below its limit that starts again with each such row or with each watchdog. ae would
    /// then never call for the owner.
    #[test]
    fn a_count_of_reminders_below_its_limit_goes_on() {
        let world = World::new("ends-below");
        world.refuses_reminders();
        let mut watch = Watch::start(&world, "ends-below-a");
        world.runs_until(&mut watch, [(2, 0); 3]);
        watch.crashes();
        assert_eq!(world.hands_on(), [Some(2); 3], "SETUP: the count stays");
        world.hears_of_the_leads();
        let mut watch = Watch::start(&world, "ends-below-b");
        world.comes_to(&mut watch, [(3, 1); 3]);
    }

    /// ae asked each seat in vain, and the session stopped in three states. The lead has its alert. The colead
    /// refused a fourth question after its alert. ae had not yet booked the alert of the worker. Then the
    /// session starts again, and all boxes are empty.
    ///
    /// RED on `1ce3ae086`: ae calls for the owner about the lead and about the worker without a try
    /// (`accounting.rs:1842`). The colead gets neither its question nor a call (`accounting.rs:1845`).
    ///
    /// Kills: both, and a new start that frees only a seat with a booked alert.
    #[test]
    fn a_session_that_starts_again_asks_each_seat_before_a_new_alert() {
        let world = World::new("again-asked");
        world.is_asked_in_vain();
        world.has_no_alert_yet(KID);
        let (at, launch) = (now() - 82_000, place(COLEAD).1);
        let said = format!("refused: {OCCUPIED}; confirmation 1/2");
        let fourth = row(at, "watchdog", "delivery-abandoned", COLEAD, launch, &said);
        world.rig.append(SESSION, &fourth);
        assert_eq!(refusals(&world.events()), [3, 4, 3, 3], "SETUP: the tries");
        assert_eq!(world.in_vain().map(|(_, calls)| calls), [1, 1, 0], "SETUP");
        world.restarts();
        world.gets_each_question("again-asked");
    }

    /// The same with an alert for each seat, and a person left a draft in each box after the new start. After
    /// two refusals each seat writes a memo.
    ///
    /// RED on `1ce3ae086`: ae calls for the owner about each seat at once, without a try
    /// (`accounting.rs:1842`).
    ///
    /// Kills: a call before the third refusal, no call after it, more than three tries for a question, a memo
    /// that ends an alert from before the start and with it the new count, and a new watchdog that counts as
    /// a new start.
    #[test]
    fn a_session_that_starts_again_tries_each_question_three_times() {
        let world = World::new("again-draft");
        world.is_asked_in_vain();
        assert_eq!(world.in_vain(), [(3, 1), (3, 1), (6, 1)], "SETUP");
        world.restarts();
        for (seat, ..) in SEATS {
            world.types(seat);
        }
        let mut watch = Watch::start(&world, "again-draft-a");
        world.runs_until(&mut watch, [(5, 1), (5, 1), (8, 1)]);
        for (seat, ..) in SEATS {
            let memo = own(now(), seat, "memo", "plan", "");
            world.rig.append(SESSION, &memo);
        }
        // ae owes the worker two messages, and one alert covers both.
        let bound = [(6, 2), (6, 2), (12, 2)];
        world.comes_to(&mut watch, bound);
        watch.stop();
        let mut watch = Watch::start(&world, "again-draft-b");
        world.comes_to(&mut watch, bound);
        // The news names its number, and the question names the launch.
        let each = ["1", place(KID).1].map(|about| world.refused(KID, about));
        assert_eq!(each, [6, 6], "three new ones each: {}", world.journal());
    }

    /// The colead answered the first question about its `done`, and a draft refused the second one three
    /// times. The lead did not answer its question yet. Then the session starts again, and all boxes are
    /// empty.
    ///
    /// RED on `1ce3ae086`: ae calls for the owner about the colead without a try (`accounting.rs:1842`).
    ///
    /// Kills: that call, and a new start that forgets too much. Without its answer the colead gets the first
    /// question again, and without the question that landed the lead gets it twice.
    #[test]
    fn a_session_that_starts_again_keeps_each_question_and_answer() {
        let world = World::new("again-keeps");
        world.records("idle_nudge_secs", "300");
        world.declared(LEAD, "waiting-agent", "");
        world.declared(COLEAD, "done", "");
        let (day, (slot, launch)) = (now() - 86_400, place(COLEAD));
        let words = "confirmation 1/2";
        for sign in [
            row(
                day + 600,
                "watchdog",
                "done-challenge",
                COLEAD,
                launch,
                words,
            ),
            own(day + 900, COLEAD, "state", "done", ""),
        ] {
            world.rig.append(SESSION, &sign);
        }
        let said = format!("refused: {OCCUPIED}; confirmation 2/2");
        world.failed_three_times(COLEAD, ("delivery-abandoned", launch, said.as_str()), &[]);
        let at = now() - 10;
        let landed = row(at, "watchdog", "wait-challenge", LEAD, place(LEAD).1, WAITS);
        world.rig.append(SESSION, &landed);
        let (events, clock) = (world.events(), Timestamp::now());
        let owed = done_progress(&events, SESSION, slot, COLEAD, Some(launch), clock, 300, 2);
        let is_second = matches!(
            owed,
            DoneProgress::ChallengeDue {
                confirmations: 1,
                attempts: 3,
                ..
            }
        );
        assert!(is_second, "SETUP: {owed:?}");
        world.restarts();
        let told = || {
            let first = world.pasted(COLEAD, "confirmation 1 of 2").len();
            let second = world.pasted(COLEAD, "confirmation 2 of 2").len();
            let twice = world.pasted(LEAD, "Wait check").len();
            (first, second, twice, world.calls(COLEAD))
        };
        let wanted = (0, 1, 0, 1);
        let mut watch = Watch::start(&world, "again-keeps");
        for _ in 0..12 {
            if told() != wanted {
                watch.cycles(1);
                std::thread::sleep(POLL * 8);
            }
        }
        watch.cycles(2);
        assert_eq!(told(), wanted, "{}", world.journal());
    }

    /// No reminder reached any seat yesterday, and ae booked the alerts. Then the session starts again, and
    /// all boxes are empty.
    ///
    /// RED on `1ce3ae086`: the old alert still holds back each reminder (`accounting.rs:1536`), because
    /// `cycle_observe.rs:561` does not ask when the session started. ae shows no alert, so nobody hears of
    /// these seats.
    ///
    /// Kills: that silence, and a call for the owner about a seat whose box is empty.
    #[test]
    fn a_session_that_starts_again_reminds_each_seat() {
        let world = World::new("again-remind");
        world.records("idle_nudge_secs", "1");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        for (seat, ..) in SEATS {
            world.is_unreachable_since_a_day(seat, "delivery-abandoned", &refused);
        }
        assert!(world.needs_the_owner(LEAD), "SETUP: {}", world.brief());
        world.restarts();
        assert!(!world.needs_the_owner(LEAD), "SETUP: {}", world.brief());
        let after = || {
            SEATS.map(|(seat, ..)| {
                let reminded = !world.pasted(seat, REMINDER).is_empty();
                (seat, reminded, world.calls(seat))
            })
        };
        let wanted: [(&str, bool, usize); 3] = SEATS.map(|(seat, ..)| (seat, true, 1));
        let mut watch = Watch::start(&world, "again-remind");
        for _ in 0..12 {
            if after() != wanted {
                watch.cycles(1);
                std::thread::sleep(POLL * 8);
            }
        }
        assert_eq!(after(), wanted, "{}", world.journal());
    }

    /// ae reminded each seat twice and then called for the owner. The lead has an idle box, the colead had no
    /// turn since its start, and the worker waits and did not answer the question about that. Then each alert
    /// ends: both leads write a memo, and a prompt came to the pane of the worker and went again.
    ///
    /// RED on `81d897898`: each alert ends, but the count of reminders stays above its limit. Then ae neither
    /// reminds the seat nor calls for the owner. That is `accounting.rs:1541` for the lead and
    /// `accounting.rs:787` for the others, which come there from line 1630 and from line 832.
    ///
    /// Kills: that silence, a repair for an idle box alone, one for a record of the seat alone, a call without
    /// two new reminders, and reminders that go on after the call.
    #[test]
    fn a_seat_that_ignored_its_reminders_is_reminded_again_after_the_alert() {
        let world = World::new("nudge-ends");
        world.takes_reminders();
        world.had_no_turn(COLEAD);
        world.ignores_a_question(KID, "waiting-agent");
        world.holds_instructions();
        let mut watch = Watch::paced(&world, "nudge-ends", "0");
        world.settles_at(&mut watch, World::reminded, [(2, 1); 3]);
        let prompt = |action, said| row(now(), "watchdog", action, KID, "", said);
        for end in [
            own(now(), LEAD, "memo", "plan", ""),
            own(now(), COLEAD, "memo", "plan", ""),
            prompt("human-prompt", "human-only prompt on the pane"),
            prompt(
                "human-prompt-cleared",
                "the human-only prompt is gone from the pane",
            ),
        ] {
            world.rig.append(SESSION, &end);
        }
        world.settles_at(&mut watch, World::reminded, [(4, 2); 3]);
    }

    /// The same for three idle boxes, but a crash ends the watchdog while the alerts stand. Then both leads
    /// write a memo, and a peer reaches the worker. The next watchdog starts after that.
    ///
    /// RED on `81d897898`: the next watchdog reads the count from the pane (`accounting.rs:1674`), and
    /// `accounting.rs:1541` is silent again.
    ///
    /// Kills: a count that falls only in a watchdog that saw the alert stand, a reminder in the cycle that
    /// finds the end, and a message to the seat that ends this alert. A message that arrives does not say
    /// that the seat does something.
    #[test]
    fn a_new_watchdog_reminds_a_seat_that_did_something_since_its_alert() {
        let world = World::new("nudge-carry");
        world.takes_reminders();
        let mut watch = Watch::start(&world, "nudge-carry-a");
        let ignored = [(2, 1); 3];
        world.settles_at(&mut watch, World::reminded, ignored);
        watch.crashes();
        let count = |carry: IdleCarry| carry.nudges;
        let kept = world.carried().map(|carry| carry.map(count));
        assert_eq!(kept, [Some(3); 3], "SETUP: the count stays");
        for sign in [
            own(now(), LEAD, "memo", "plan", ""),
            own(now(), COLEAD, "memo", "plan", ""),
            row(now(), "scout", "send", KID, "", "the build is green"),
        ] {
            world.rig.append(SESSION, &sign);
        }
        let mut watch = Watch::start(&world, "nudge-carry-b");
        let first = world.reminded();
        assert_eq!(first, ignored, "one cycle: {}", world.journal());
        world.settles_at(&mut watch, World::reminded, [(4, 2), (4, 2), (2, 1)]);
    }

    /// Each seat waits since yesterday and did not answer the question of ae about that. The lead, which is
    /// blocked, and the worker ignored two reminders. Three reminders to the colead were refused. So ae called
    /// for the owner about each. A crash ends the watchdog, and all three alerts still stand.
    ///
    /// RED on `81d897898`: a seat that waits has no idle time, so its pane keeps no count for the next watchdog
    /// (`accounting.rs:1681`). That one reminds each seat again and then calls for the owner again. It comes
    /// from line 1429 for the lead and from line 832 for the others.
    ///
    /// Kills: that second call with each start of a watchdog, a repair for one of the two waits alone, and one
    /// for reminders that arrived alone.
    #[test]
    fn a_new_watchdog_is_silent_about_a_waiting_seat_while_its_alert_stands() {
        let world = World::new("nudge-waits");
        world.records("idle_nudge_secs", "1");
        world.scripts_send_to(&[COLEAD], &["nudge"], REFUSES);
        for (seat, state) in [
            (LEAD, "blocked"),
            (COLEAD, "waiting-agent"),
            (KID, "waiting-agent"),
        ] {
            world.ignores_a_question(seat, state);
        }
        let called = [(2, 1), (3, 1), (2, 1)];
        let mut watch = Watch::start(&world, "nudge-waits-a");
        world.settles_at(&mut watch, World::told, called);
        watch.crashes();
        let mut watch = Watch::start(&world, "nudge-waits-b");
        world.settles_at(&mut watch, World::told, called);
    }

    /// Each seat is idle for an hour, and ae reminds a seat after five minutes. The lead ignored two reminders,
    /// and ae called for the owner. The colead ignored two as well, but ae has not called yet. The worker got
    /// one reminder. A crash ended the watchdog, and each seat writes a memo before the next one starts.
    ///
    /// Guard. The base never reminds the lead again.
    ///
    /// Kills: an end that keeps the old idle time. The lead would get two reminders and the owner a call within
    /// three cycles after the memo. It also kills a memo that ends a count while no alert stands: the call about
    /// the colead is still due, and the worker gets one more reminder before its call. Both also show that the
    /// next watchdog reads the idle time from the pane.
    #[test]
    fn a_seat_that_did_something_has_a_new_idle_time() {
        let world = World::new("nudge-pace");
        world.takes_reminders();
        world.records("idle_nudge_secs", "300");
        Watch::start(&world, "nudge-pace-a").crashes();
        let since_epoch = now() - 3_600;
        let carries = world.carried();
        for ((seat, ..), (carry, nudges)) in
            SEATS.into_iter().zip(carries.into_iter().zip([3, 2, 1]))
        {
            let carry = IdleCarry {
                since_epoch,
                nudges,
                ..carry.expect("SETUP: an idle seat")
            };
            let (pane, carry) = (world.pane(seat), encode_idle(carry));
            let keep = ["set-option", "-p", "-t", pane, "@ae_observed", &carry];
            world.rig.tmux(&keep);
            if seat == LEAD {
                world.ignored_its_reminders(seat, since_epoch);
            }
            world
                .rig
                .append(SESSION, &own(now(), seat, "memo", "plan", ""));
        }
        let before = world.reminded();
        assert_eq!(before, [(0, 1), (0, 0), (0, 0)], "SETUP: one old call");
        let mut watch = Watch::start(&world, "nudge-pace-b");
        let paced = [(0, 1), (0, 1), (1, 1)];
        world.settles_at(&mut watch, World::reminded, paced);
    }

    /// Each seat ignored its reminders yesterday, and ae called for the owner. Then the session starts again.
    ///
    /// Guard: green on `81d897898`, and red on `1ce3ae086`, where the old alert held back each reminder.
    ///
    /// Kills: that silence, and a call for the owner without two new reminders.
    #[test]
    fn a_session_that_starts_again_reminds_a_seat_that_ignored_its_reminders() {
        let world = World::new("nudge-again");
        for (seat, ..) in SEATS {
            world.ignored_its_reminders(seat, now() - 82_000);
        }
        world.takes_reminders();
        world.restarts();
        let mut watch = Watch::start(&world, "nudge-again");
        world.settles_at(&mut watch, World::reminded, [(2, 2); 3]);
    }

    /// Peers did not reach the seat either, so the alert of the seat itself stands. ae counts its own
    /// refused tries, but it has not booked an alert about them. Then the box is free.
    ///
    /// Guard: green on `aee7ca982`.
    ///
    /// Kills: a free box that ends that alert but leaves the counts of ae. The next refusal then calls
    /// for the owner, and not the third one.
    #[test]
    fn a_free_box_ends_the_counts_under_the_alert_of_the_seat_too() {
        let world = World::new("ends-seat");
        world.is_asked_in_vain();
        let mut journal = world.events();
        journal.retain(|row| row.action != "alert");
        let said = format!(
            "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that \
             landed; newest: {PROMPT}"
        );
        for (seat, ..) in SAID {
            let start = world.start_of(seat, place(seat).1);
            let alert = row(now() - 82_500, "watchdog", "alert", seat, &start, &said);
            let [.., (_, free)] = ends_of(seat);
            let rows = [vec![alert], free].concat();
            let wanted: [u32; 4] = OWED.map(|(owner, _)| if owner == seat { 0 } else { 3 });
            assert_eq!(refusals_after(&journal, &rows), wanted, "{seat}");
        }
    }

    /// ae asked each seat in vain. Then a peer reached the lead, whose box is empty now. The drafts of the
    /// colead and of the worker still stand, and so do their alerts.
    ///
    /// Guard. ae tries no seat whose alert stands while a draft is in its box.
    ///
    /// Kills: the end of one alert that also ends the counts of the other seats. ae would then wait for
    /// each draft three more times and call the owner again.
    #[test]
    fn the_end_of_one_alert_starts_no_try_for_another_seat() {
        let world = World::new("ends-one");
        world.is_asked_in_vain();
        let hello = "the build is green";
        let landed = row(now() - 79_200, "scout", "send", LEAD, "", hello);
        world.rig.append(SESSION, &landed);
        let others = [COLEAD, KID];
        for seat in others {
            world.types(seat);
        }
        let before = others.map(|seat| world.failures(seat));
        let mut watch = Watch::start(&world, "ends-one");
        watch.cycles(4);
        world.got(LEAD, "Wait check", 1);
        for seat in others {
            world.got(seat, "", 0);
        }
        let after = others.map(|seat| world.failures(seat));
        assert_eq!(after, before, "{}", world.journal());
    }

    /// This session has the role of the orchestrator, and its lead had no turn since its start. A draft
    /// refused three reminders yesterday, and the box is empty now. No overview is due, so nothing but the
    /// free box can end the alert.
    ///
    /// RED on `9a6b0a06c`: a screen without a state holds back the orchestrator's own restart, and that
    /// hold kept the alert too. Green on `aee7ca982`.
    ///
    /// Kills: an orchestrator that nobody reaches for days while its box is empty.
    #[test]
    fn the_orchestrator_before_its_first_turn_has_a_free_box_too() {
        let world = World::new("free-role");
        world.records("meta_agent", "true");
        world.records("sweep_sec", "0");
        let meta = fs::read(world.rig.dir(SESSION).join("meta")).expect("SETUP: the meta");
        let role = ae::meta::meta_agent_role(&meta);
        assert_eq!(role, ae::meta::MetaAgentRole::Role, "SETUP: the role");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(LEAD, "delivery-abandoned", &refused);
        world.had_no_turn(LEAD);
        let mut watch = Watch::begin(&world, "free-role");
        let freed = world.freed(LEAD);
        assert!(freed.is_empty(), "one look is not two: {freed:?}");
        watch.cycles(3);
        let freed = world.freed(LEAD);
        assert_eq!(freed.len(), 1, "{freed:?}\n{}", world.journal());
    }

    /// A turn of the colead runs, and the box under it is empty. Then the turn ends.
    ///
    /// Guard. The base ends an alert only on an idle screen.
    ///
    /// Kills: an empty box that ends an alert while a turn runs.
    #[test]
    fn an_empty_box_under_a_running_turn_ends_no_alert() {
        let world = World::new("free-busy");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(COLEAD, "delivery-abandoned", &refused);
        let turn = "✳ Thinking… (3s · esc to interrupt)";
        world.client_shows(COLEAD, "fresh", turn, "Thinking");
        let read = classify(&world.screen(&world.colead), ToolKind::Claude);
        assert_eq!(read, HarnessState::Busy, "SETUP: a turn runs");
        let mut watch = Watch::start(&world, "free-busy");
        watch.cycles(4);
        let freed = world.freed(COLEAD);
        assert!(freed.is_empty(), "a turn runs: {freed:?}");
        assert!(world.needs_the_owner(COLEAD), "{}", world.brief());

        let running = world.rig.receipt(A, COLEAD).with_extension("fresh");
        fs::remove_file(running).expect("SETUP: the turn ended");
        world.draws(COLEAD, "Crunched");
        watch.cycles(3);
        let freed = world.freed(COLEAD);
        assert_eq!(freed.len(), 1, "control: {freed:?}\n{}", world.journal());
    }

    /// The colead had no turn since its start. First a draft of a person stands in its box, and then a
    /// question stands in the place of the box.
    ///
    /// Guard. The base ends no alert of a seat without a turn.
    ///
    /// Kills: a screen without a state that counts as a free box.
    #[test]
    fn a_box_before_the_first_turn_that_takes_no_message_ends_no_alert() {
        let world = World::new("free-start");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(COLEAD, "delivery-abandoned", &refused);
        world.had_no_turn(COLEAD);
        world.types(COLEAD);
        let mut watch = Watch::start(&world, "free-start");
        let mut stays = |blocked: &str| {
            watch.cycles(3);
            let freed = world.freed(COLEAD);
            assert!(freed.is_empty(), "{blocked}: {freed:?}");
            assert!(
                world.needs_the_owner(COLEAD),
                "{blocked}: {}",
                world.brief()
            );
        };
        stays("a draft");
        world.client_shows(COLEAD, "screen", QUESTION, "sandboxing");
        stays("a question");
    }

    /// The box is free in every other cycle only.
    ///
    /// Guard. The base has no such end at all.
    ///
    /// Kills: two free cycles that are counted without the draft between them.
    #[test]
    fn a_box_that_is_free_for_a_single_cycle_ends_no_alert() {
        let world = World::new("free-once");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(LEAD, "delivery-abandoned", &refused);
        world.types(LEAD);
        let mut watch = Watch::start(&world, "free-once");
        for _ in 0..3 {
            world.clears(LEAD);
            watch.cycles(1);
            world.types(LEAD);
            watch.cycles(1);
        }
        let freed = world.freed(LEAD);
        assert!(freed.is_empty(), "never two in a row: {freed:?}");
        assert!(world.needs_the_owner(LEAD), "{}", world.brief());
    }

    /// The box is free at each look, and the alert names no start. First the tool starts again between two
    /// looks. Then `ps` hides the name of the same process for one look, so ae does not know its start.
    ///
    /// Guard: green on `475d388f4`. RED on `eca2fbd73`: two looks there never compare the starts.
    ///
    /// Kills: an alert that ends after two looks at two known starts, or after one look at a known start
    /// and one at an unknown start, in either order, and the process of the pane in the place of an
    /// unknown start.
    #[test]
    fn two_looks_at_a_free_box_count_only_for_one_start() {
        let world = World::new("free-starts");
        world.starts_as_the_tool(LEAD);
        let mut watch = Watch::start(&world, "free-starts");
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        let alert = format!("nudge unreachable/occupied — {BOOKED} (idle 10m)");
        for (action, said) in [("delivery-abandoned", refused), ("alert", alert)] {
            let failed = row(now(), "watchdog", action, LEAD, "", &said);
            world.rig.append(SESSION, &failed);
        }
        let mut look = |freed: usize, start: &str| {
            watch.cycles(1);
            let rows = world.freed(LEAD);
            assert_eq!(rows.len(), freed, "{start}: {rows:?}\n{}", world.journal());
        };
        look(0, "a known start");
        world.starts_as_the_tool(LEAD);
        look(0, "another known start");
        world.client_shows(LEAD, "named", "perl", "as perl");
        look(0, "an unknown start after a known one");
        world.client_shows(LEAD, "named", "claude", "as claude");
        look(0, "a known start after an unknown one");
        look(1, "control: the same known start");
    }

    /// The last nudges were pasted, and nobody saw them submitted. The box is empty now.
    ///
    /// Guard. That is the rule of the base.
    ///
    /// Kills: an empty box that ends an alert about an unconfirmed paste, and an alert that a delivery
    /// ends no longer.
    #[test]
    fn an_alert_after_an_unconfirmed_paste_ends_only_with_a_delivery() {
        let world = World::new("free-unsure");
        world.is_unreachable_since_a_day(LEAD, "nudge", UNCONFIRMED);
        let mut watch = Watch::start(&world, "free-unsure");
        watch.cycles(4);
        let freed = world.freed(LEAD);
        assert!(freed.is_empty(), "the box proves nothing: {freed:?}");
        assert!(world.needs_the_owner(LEAD), "{}", world.brief());
        let hello = [LEAD, "please look at the build"];
        let sent = world
            .rig
            .helper(SESSION, "send", &hello, Some(&world.colead));
        assert_eq!(sent.0, Some(0), "SETUP: a message lands: {sent:?}");
        watch.cycles(2);
        assert!(!world.needs_the_owner(LEAD), "{}", world.brief());
    }

    /// Each box refused two notices of ae before the alert: about a slim start and about a dead worker.
    /// The nudges of the lead were pasted, and nobody saw them submitted. The challenges of the colead
    /// were refused, and so was the news for the worker that its target is done. All boxes are empty
    /// now.
    ///
    /// RED on `05f459ae9`: the newest refusal decides, so the free box ends the alert of the lead.
    ///
    /// Kills: a notice that counts as the cause of an alert, and a refused challenge or refused news of a
    /// target that counts as a notice, so that a free box ends the alert no longer.
    #[test]
    fn a_refused_notice_does_not_hide_an_unconfirmed_nudge() {
        let world = World::new("free-notice");
        let slim = "Slim worker scout started with 30503 input tokens.";
        let notices = [(TALK, slim), ("scout", "worker scout is DEAD")];
        let challenge = format!("refused: {OCCUPIED}; waiting-agent confirmation 1/3");
        let news = format!("refused: {OCCUPIED}; target done");
        let (_, launch) = place(COLEAD);
        for (seat, failed) in [
            (LEAD, ("nudge", "", UNCONFIRMED)),
            (COLEAD, ("delivery-abandoned", launch, challenge.as_str())),
            (KID, ("delivery-abandoned", "1", news.as_str())),
        ] {
            world.is_unreachable_behind(seat, failed, &notices);
        }
        for seat in [LEAD, COLEAD] {
            assert!(world.needs_the_owner(seat), "SETUP: {seat} is unreachable");
        }
        let mut watch = Watch::start(&world, "free-notice");
        watch.cycles(4);
        let freed = world.freed(LEAD);
        assert!(freed.is_empty(), "the box proves nothing: {freed:?}");
        assert!(world.needs_the_owner(LEAD), "{}", world.brief());
        for seat in [COLEAD, KID] {
            let freed = world.freed(seat);
            let journal = world.journal();
            assert_eq!(freed.len(), 1, "control, {seat}: {freed:?}\n{journal}");
        }
        assert!(!world.needs_the_owner(COLEAD), "{}", world.brief());
    }

    /// A9: the last nudges of the lead and of the worker were pasted, and nobody saw them submitted. The
    /// box of each is empty, so no draft explains it. The nudges of the colead were refused before
    /// the paste, and its box is free again. The proven orchestrator runs beside the session.
    ///
    /// RED on `05f459ae9`: an empty box keeps each alert off the phone.
    ///
    /// Kills: silence about a lead that swallows each paste, one more message for each cycle or each
    /// watchdog, one without the seat, the session, the time or a word on what to do, one that blames a
    /// draft, and one about a seat that takes messages again or about a worker.
    #[test]
    fn the_owner_hears_once_of_a_lead_that_swallows_each_paste() {
        let world = World::new("free-told");
        let role = world.with_a_role();
        let since = now() - 86_400 + 3_800;
        for seat in [LEAD, KID] {
            world.is_unreachable_since_a_day(seat, "nudge", UNCONFIRMED);
        }
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(COLEAD, "delivery-abandoned", &refused);
        for run in ["free-told-a", "free-told-b"] {
            let mut watch = Watch::start(&world, run);
            watch.cycles(3);
            watch.stop();
        }
        let freed = world.freed(COLEAD);
        assert_eq!(freed.len(), 1, "control: {freed:?}\n{}", world.journal());

        let told = phone_gets(&role, "");
        assert_eq!(told.len(), 1, "one message: {told:?}\n{}", world.journal());
        let said = &told[0];
        assert!(
            names(said, LEAD) && names(said, SESSION),
            "who it is: {said}"
        );
        let clock = |at: i64| Timestamp::from_epoch(at).to_string()[11..16].to_owned();
        let is_dated = [since, since + 60]
            .map(clock)
            .iter()
            .any(|at| said.contains(at));
        assert!(is_dated, "since the alert at {}: {said}", clock(since));
        let lower = said.to_lowercase();
        assert!(lower.contains("unreachable"), "what is wrong: {said}");
        let helps = ["check", "look", "restart", "relaunch", "attach"];
        let is_help = helps.iter().any(|word| lower.contains(word));
        assert!(is_help, "what helps: {said}");
        assert!(!lower.contains("unsent text"), "its box is empty: {said}");
        let twice = phone_gets(&world.rig.dir(SESSION), "");
        assert!(twice.is_empty(), "twice with `also`: {twice:?}");
        assert!(world.needs_the_owner(LEAD), "{}", world.brief());
    }

    /// A9 for alerts that stood before this watchdog. ae repeats a challenge while the box is empty, and
    /// workers go on writing to their lead, so most such alerts have a later message that nobody saw
    /// submitted. Here a worker wrote to the lead, and ae challenged the colead, whose earlier nudges a
    /// draft had refused. Both boxes are empty.
    ///
    /// RED on `05f459ae9`: an empty box keeps each alert off the phone.
    ///
    /// Kills: a rule that looks at the attempts before the alert only, or that takes a later unconfirmed
    /// message for a reason to say nothing.
    #[test]
    fn a_later_unconfirmed_message_does_not_silence_the_notice() {
        let world = World::new("free-later");
        let role = world.with_a_role();
        world.is_unreachable_since_a_day(LEAD, "nudge", UNCONFIRMED);
        let refused = format!("refused: {OCCUPIED}; idle 10m");
        world.is_unreachable_since_a_day(COLEAD, "delivery-abandoned", &refused);
        let (at, (_, launch)) = (now() - 3_600, place(COLEAD));
        let written = "[unconfirmed] the build is green";
        let asked = "[unconfirmed] waiting-agent confirmation 1/3";
        for later in [
            row(at, KID, "send", LEAD, "", written),
            row(at, "watchdog", "wait-challenge", COLEAD, launch, asked),
        ] {
            world.rig.append(SESSION, &later);
        }
        let mut watch = Watch::start(&world, "free-later");
        watch.cycles(3);
        let told = phone_gets(&role, "");
        for seat in [LEAD, COLEAD] {
            let about = told.iter().filter(|said| names(said, seat)).count();
            assert_eq!(about, 1, "{seat}: {told:?}\n{}", world.journal());
            let freed = world.freed(seat);
            assert!(freed.is_empty(), "the box proves nothing: {freed:?}");
            assert!(world.needs_the_owner(seat), "{}", world.brief());
        }
        assert_eq!(told.len(), 2, "one message for each: {told:?}");
    }
}

/// S3: the notice to the lead about a slim worker that started too big.
mod slim {
    use super::*;

    const NOTICE: &str = "Slim worker kid";
    const GIVEN_UP: &str = "slim-notice-missed";

    /// Whether ae can address the lead.
    type Switch = fn(&World, bool);

    impl World {
        /// The worker runs slim, and its first request had 30,503 tokens. ae owes nobody instructions.
        fn started_too_big(&self) {
            let account = self.rig.scratch.join("account");
            let store = account
                .join("projects")
                .join(ae::carry::project_key(&self.rig.scratch));
            fs::create_dir_all(&store).expect("SETUP: the account");
            fs::write(self.rig.root.join("slim-rules.md"), "Hard limits.\n")
                .expect("SETUP: the core text");
            let talk = concat!(
                r#"{"type":"user","isSidechain":false,"timestamp":"2026-12-01T08:00:00.000Z","message":{"role":"user","content":"Read the brief."}}"#,
                "\n",
                r#"{"type":"assistant","isSidechain":false,"timestamp":"2026-12-01T08:00:01.000Z","requestId":"req-1","message":{"id":"msg-1","type":"message","role":"assistant","model":"claude-opus-5-6","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":18000,"cache_read_input_tokens":12500,"output_tokens":7}}}"#,
                "\n",
            );
            fs::write(store.join(format!("{TALK}.jsonl")), talk).expect("SETUP: its transcript");
            let (slot, _) = place(KID);
            let account = account.display().to_string();
            for (key, value) in [
                ("slim", "on"),
                ("harness_session", TALK),
                ("config_home", account.as_str()),
            ] {
                self.records(&format!("{key}.{slot}"), value);
            }
            self.holds_instructions();
        }

        /// The pane of the lead carries its name, or none, and then ae does not find the lead.
        fn names_the_lead(&self, is_named: bool) {
            let mut stamp = vec!["set-option", "-p", "-t", &self.lead];
            stamp.extend(if is_named {
                ["@ae_agent", LEAD]
            } else {
                ["-u", "@ae_agent"]
            });
            self.rig.tmux(&stamp);
        }

        /// The launch row of the lead is whole, or it is empty and proves no launch.
        fn proves_the_lead(&self, is_whole: bool) {
            let (slot, launch) = place(LEAD);
            let value = if is_whole { launch } else { "" };
            self.records(&format!("launch_id.{slot}"), value);
        }
    }

    /// ae cannot address the lead in the first two cycles. Nothing was pasted, and ae knows it.
    ///
    /// RED on `05f459ae9`: it takes the first try for an uncertain one, and the lead never hears of it.
    ///
    /// Kills: a notice that ends with a try which reached no pane, a rule for one of the two causes only,
    /// and a second notice after the first one landed.
    #[test]
    fn a_lead_that_ae_cannot_address_for_a_while_is_told_later() {
        let ways: [(&str, Switch); 2] = [
            ("slim-no-name", World::names_the_lead),
            ("slim-no-launch", World::proves_the_lead),
        ];
        for (tag, is_addressable) in ways {
            let world = World::new(tag);
            world.started_too_big();
            is_addressable(&world, false);
            let mut watch = Watch::begin(&world, tag);
            watch.cycles(1);
            world.got(LEAD, NOTICE, 0);
            is_addressable(&world, true);
            for cycles in [2, 3] {
                watch.cycles(cycles);
                world.got(LEAD, NOTICE, 1);
            }
        }
    }

    /// The pane of the lead carries no name for five cycles. The documents promise three tries and then a
    /// row.
    ///
    /// RED on `05f459ae9`: the notice ends after one try, and no row says so.
    ///
    /// Kills: tries without an end, an end without a word, and one more row for each cycle.
    #[test]
    fn a_notice_that_never_finds_the_lead_ends_with_one_row() {
        let world = World::new("slim-missed");
        world.started_too_big();
        world.names_the_lead(false);
        let mut watch = Watch::begin(&world, "slim-missed");
        watch.cycles(5);
        let ends = world
            .events()
            .into_iter()
            .filter(|row| row.action == GIVEN_UP);
        let ends: Vec<Event> = ends.collect();
        let [end] = ends.as_slice() else {
            panic!("one row: {ends:?}\n{}", world.journal());
        };
        assert_eq!(end.reference.as_deref(), Some(TALK), "{end:?}");
        let said = end.summary.as_deref().unwrap_or_default();
        assert!(said.contains(KID) && said.contains("30503"), "{end:?}");
        world.names_the_lead(true);
        watch.cycles(2);
        world.got(LEAD, NOTICE, 0);
    }
}

/// D5: a chat or app window at a rename.
mod rename {
    use super::*;

    const RENAMED: &str = "haven";
    /// The app says why the owner cannot write now.
    const HELD: &str = "not writing:";

    impl World {
        /// The owner opens the window of the session, which `kind` makes a `chat` or an `app`. Returns
        /// its pane.
        fn opens_a_window(&self, kind: &str) -> String {
            let config = fs::read_to_string(&self.rig.config).expect("SETUP: the config");
            let config = config.replace("chat = off", &format!("chat = {kind}"));
            fs::write(&self.rig.config, config).expect("SETUP: the kind of the window");
            let home = self.rig.scratch.display().to_string();
            for args in [
                ["set-option", "-t", SESSION, "@ae_main_pane", &self.lead],
                ["set-option", "-t", SESSION, "default-size", "160x45"],
                ["set-environment", "-t", SESSION, "HOME", &home],
            ] {
                self.rig.tmux(&args);
            }
            let opened = self.rig.run(&["_console"], Some(&self.lead));
            assert_eq!(opened.0, Some(0), "SETUP: the window opens: {opened:?}");
            let stamps = "#{@ae_console}|#{pane_id}";
            let panes = ["list-panes", "-s", "-t", SESSION, "-F", stamps];
            let panes = self.rig.tmux(&panes);
            let pane = panes
                .lines()
                .find_map(|row| row.strip_prefix(A)?.strip_prefix('|'))
                .expect("SETUP: the pane of the window")
                .to_owned();
            self.until("SETUP: the window is ready", || {
                self.screen(&pane).contains(if kind == "app" {
                    "Enter writes"
                } else {
                    "to lead>"
                })
            });
            pane
        }

        /// The process in `pane`. A restart of the window changes it.
        fn process(&self, pane: &str) -> String {
            let ask = ["display-message", "-p", "-t", pane, "#{pane_pid}"];
            self.rig.tmux(&ask).trim().to_owned()
        }

        /// The owner types `text` into `pane`.
        fn enters(&self, pane: &str, text: &str) {
            self.rig.tmux(&["send-keys", "-t", pane, "-l", text]);
        }

        /// The owner presses `key` in `pane`.
        fn presses(&self, pane: &str, key: &str) {
            self.rig.tmux(&["send-keys", "-t", pane, key]);
        }

        /// `pane` comes to a screen that `met` accepts.
        #[track_caller]
        fn shows(&self, pane: &str, what: &str, met: impl Fn(&str) -> bool) {
            let deadline = Instant::now() + CEILING;
            loop {
                let screen = self.screen(pane);
                if met(&screen) {
                    return;
                }
                assert!(Instant::now() < deadline, "{what}: {screen}");
                std::thread::sleep(POLL);
            }
        }

        /// The owner starts to write in the app. If a read of the app met a rename halfway, it may hold
        /// the first try, so the owner tries again.
        #[track_caller]
        fn writes_in_the_app(&self, pane: &str) {
            let deadline = Instant::now() + CEILING;
            loop {
                self.enters(pane, "i");
                self.shows(pane, "the app answers", |screen| {
                    writing(screen) || screen.contains(HELD)
                });
                let screen = self.screen(pane);
                if writing(&screen) {
                    return;
                }
                assert!(Instant::now() < deadline, "the app takes text: {screen}");
                self.presses(pane, "Escape");
                self.shows(pane, "the app browses", |screen| !screen.contains(HELD));
                std::thread::sleep(Duration::from_secs(1));
            }
        }

        /// The lead has read a message with `line`.
        fn is_read(&self, line: &str) -> bool {
            let read = self.rig.received(A, LEAD);
            read.iter().any(|text| text.contains(line))
        }

        /// `ae rename`. Returns all that it says.
        fn renames(&self) -> String {
            let (code, out, err) = self.rig.run(&["rename", SESSION, RENAMED], None);
            assert_eq!(code, Some(0), "the rename succeeds: {out}{err}");
            out + &err
        }
    }

    /// The owner has a line in the window that is not sent yet.
    ///
    /// RED on the base: it restarts the window at once, and the line is gone from the screen.
    ///
    /// Kills: a lost draft, a kept window that nobody hears of, and words without the kind of the window,
    /// the old name or a way to refresh it.
    #[test]
    fn a_window_with_a_draft_runs_on_and_the_rename_says_so() {
        for kind in ["chat", "app"] {
            let world = World::new(&format!("rename-{kind}"));
            let pane = world.opens_a_window(kind);
            if kind == "app" {
                world.rig.tmux(&["send-keys", "-t", &pane, "-l", "i"]);
                world.until("SETUP: the app takes text", || {
                    writing(&world.screen(&pane))
                });
            }
            world.rig.tmux(&["send-keys", "-t", &pane, "-l", DRAFT]);
            world.until("SETUP: the draft is in the window", || {
                world.screen(&pane).contains(DRAFT)
            });
            let process = world.process(&pane);

            let said = world.renames();
            assert_eq!(world.process(&pane), process, "{kind} runs on: {said}");
            let more = " and the rest";
            world.rig.tmux(&["send-keys", "-t", &pane, "-l", more]);
            let whole = format!("{DRAFT}{more}");
            world.until("the owner goes on with the draft", || {
                world.screen(&pane).contains(&whole)
            });
            let hint: Vec<&str> = said.lines().filter(|row| !row.contains(" → ")).collect();
            let hint = hint.join(" ").to_lowercase();
            let is_gap = |at: char| !at.is_alphanumeric() && at != '%';
            let words: Vec<&str> = hint.split(is_gap).collect();
            let window = [kind, "chat", &pane];
            assert!(
                window.iter().any(|name| words.contains(name)),
                "which: {said}"
            );
            assert!(words.contains(&SESSION), "it shows the old name: {said}");
            let ways = [
                "restart", "reopen", "refresh", "open", "close", "clear", "send",
            ];
            let is_way = |word: &&str| ways.iter().any(|way| word.starts_with(way));
            assert!(words.iter().any(is_way), "how it is refreshed: {said}");
        }
    }

    /// The owner has a line in the app that is not sent yet. In the first round the owner has left the
    /// write mode with Esc, and the app keeps such a line.
    ///
    /// RED on the base: it restarts the app, and the line is gone.
    ///
    /// Kills: an app that drops the line because the old name is gone, one that shows the line and never
    /// takes text or an Enter for it again, and a line that comes twice.
    #[test]
    fn a_line_in_a_kept_app_is_sent_under_the_new_name() {
        for browses in [true, false] {
            let world = World::new(&format!("rename-app-{browses}"));
            let pane = world.opens_a_window("app");
            world.writes_in_the_app(&pane);
            world.enters(&pane, DRAFT);
            world.shows(&pane, "SETUP: the draft is in the app", |screen| {
                screen.contains(DRAFT)
            });
            if browses {
                world.presses(&pane, "Escape");
                world.shows(&pane, "SETUP: the app keeps the draft", |screen| {
                    screen.contains("Enter writes") && screen.contains(DRAFT)
                });
            }
            let process = world.process(&pane);
            let said = world.renames();
            assert_eq!(world.process(&pane), process, "the app runs on: {said}");

            world.shows(&pane, "the app reads the new name", |screen| {
                screen.contains(RENAMED)
            });
            let screen = world.screen(&pane);
            assert!(screen.contains(DRAFT), "the draft is gone: {screen}");
            if !writing(&screen) {
                world.writes_in_the_app(&pane);
            }
            let more = " and the rest";
            world.enters(&pane, more);
            let whole = format!("{DRAFT}{more}");
            world.shows(&pane, "the owner goes on with the draft", |screen| {
                screen.contains(&whole)
            });
            world.presses(&pane, "Enter");
            world.shows(&pane, "the lead reads the line", |_| world.is_read(&whole));
            world.got(LEAD, DRAFT, 1);
        }
    }

    /// The owner has a line in the chat that is not sent yet, and presses Enter after the rename. The chat
    /// may refuse that until its next pass, and then the line stays in the box.
    ///
    /// RED on the base: it restarts the chat, and the line is gone.
    ///
    /// Kills: a kept chat that refuses each Enter because it still asks for the old name, or because it
    /// locks itself out of the folder that moved, and a line that comes twice.
    #[test]
    fn a_line_in_a_kept_chat_is_sent_under_the_new_name() {
        let world = World::new("rename-chat-sends");
        let pane = world.opens_a_window("chat");
        world.enters(&pane, DRAFT);
        let is_in_the_box = |screen: &str| {
            let last = screen.lines().rfind(|row| !row.trim().is_empty());
            last.is_some_and(|row| row.contains(DRAFT))
        };
        world.shows(&pane, "SETUP: the draft is in the chat", is_in_the_box);
        let process = world.process(&pane);
        let said = world.renames();
        assert_eq!(world.process(&pane), process, "the chat runs on: {said}");

        let deadline = Instant::now() + CEILING;
        while !world.is_read(DRAFT) {
            let screen = world.screen(&pane);
            assert!(Instant::now() < deadline, "the lead reads it: {screen}");
            if is_in_the_box(&screen) {
                world.presses(&pane, "Enter");
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        world.got(LEAD, DRAFT, 1);
    }

    /// Nobody typed in the window.
    ///
    /// Guard. The base restarts each window.
    ///
    /// Kills: an empty window that is left under the old name.
    #[test]
    fn an_empty_window_restarts_under_the_new_name() {
        for kind in ["chat", "app"] {
            let world = World::new(&format!("rename-empty-{kind}"));
            let pane = world.opens_a_window(kind);
            let process = world.process(&pane);
            let said = world.renames();
            assert_ne!(world.process(&pane), process, "{kind} restarts: {said}");
            let ask = [
                "display-message",
                "-p",
                "-t",
                &pane,
                "#{pane_start_command}",
            ];
            let command = world.rig.tmux(&ask);
            let mut words = command.split(|at: char| !at.is_alphanumeric());
            assert!(words.any(|word| word == RENAMED), "{kind}: {command}");
        }
    }
}
