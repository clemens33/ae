//! The auto-compact counter Claude Code draws itself, per seat in `ae list`.
//!
//! ORACLE: the requirement. A seat whose current composer carries the native
//! counter in one measured slot shows exactly those words, in its table row and
//! as the optional JSON member `auto_compact`. Every value from 0 to 100 shows.
//! Missing, malformed, misplaced or ambiguous evidence says nothing in both,
//! and so does a seat that is stale, unjoined or stopped. The counter is
//! display only: it costs no pane read and no other cell, and a roster without
//! one keeps its exact bytes.
//!
//! PATH: a frame in a real pane, real stepped watchdog cycles, then the real
//! `ae list` in both renderings. The form of the roster fact is the product's
//! choice, so no test names it: the damage test mutates the bytes the daemon
//! published. The frames are the public ones under
//! `tests/fixtures/harness-state`; a derived frame edits single rows of them.
#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and read their own private files"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ae::digest::Status;
use ae::json::Value;
use ae::time::Timestamp;

use super::{agent, keys, live, pane, roster, session, triple};
use crate::cli::{OwnedChild, Runner, ae};
use crate::seat_relaunch::Rig;
use crate::support::{PANE_WAIT, edit_once, is_shell, pane_command};
use crate::watchdog_step::Stepper;

#[path = "codexcontext_list_spec.rs"]
mod codexcontext_list_spec;

const NINE: &str = "9% until auto-compact";
const EIGHT: &str = "8% until auto-compact";
const NEXT: &str = "auto-compact next";
/// The other text Claude Code draws in the same two slots.
const HINT: &str = "new task? /clear to save 173.4k tokens";

/// The daemon's cadence. A fact is stale after two of them, so a loaded host
/// never ages a fact that a test has just published.
const INTERVAL: &str = "60";
/// The roster bound, written out: the contract, not the product's constant.
const ROSTER_BYTES: usize = 4096;

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../fixtures/harness-state/", $name, ".txt"))
    };
}

/// The two plain frames every derived case edits: the counter directly above
/// the box, and the counter under the mode row.
const ABOVE: &str = frame!("unknownframe/A-B-idle-fullscreen-2.1.353-80x23");
const BELOW: &str = frame!("unknownframe/Afoot-B-idle-classic-2.1.354-80x24");
/// The wide classic frame draws its counter INSIDE the status row.
const SHARED: &str = frame!("unknownframe/Astatus-B-idle-classic-2.1.354-120x40");
/// Another provider's idle frame with its own `Context 8% used`.
const CODEX: &str = frame!("codex-idle-0.156.1-200x40");

/// The measured frames with a counter in a slot of its own.
const MEASURED: [(&str, &str, &str); 11] = [
    (
        "plain",
        frame!("unknownframe/A-idle-fullscreen-2.1.353-80x23"),
        NINE,
    ),
    ("titled", ABOVE, NINE),
    (
        "busy",
        frame!("unknownframe/A-B-busy-fullscreen-2.1.353-80x23"),
        NINE,
    ),
    (
        "wide",
        frame!("unknownframe/A-B-idle-fullscreen-2.1.353-199x39"),
        NINE,
    ),
    (
        "draft",
        frame!("unknownframe/A-B-draft-fullscreen-2.1.353-199x39"),
        EIGHT,
    ),
    (
        "next-plain",
        frame!("unknownframe/Anext-idle-fullscreen-2.1.354-80x23"),
        NEXT,
    ),
    (
        "next-wide",
        frame!("unknownframe/Anext-B-idle-fullscreen-2.1.354-199x39"),
        NEXT,
    ),
    (
        "next-cut",
        frame!("unknownframe/Anext-Bcut-idle-fullscreen-2.1.354-80x23"),
        NEXT,
    ),
    (
        "next-busy",
        frame!("unknownframe/Anext-Bcut-busy-fullscreen-2.1.354-80x23"),
        NEXT,
    ),
    ("foot", BELOW, NINE),
    (
        "next-foot",
        frame!("unknownframe/Anextfoot-B-idle-classic-2.1.354-80x24"),
        NEXT,
    ),
];

/// The measured frames that draw `ctx 17%` and `5h 12%`, and no counter.
const PERCENTAGES: [(&str, &str); 3] = [
    (
        "ctx-idle",
        frame!("unknownframe/B-idle-classic-2.1.353-120x40"),
    ),
    (
        "ctx-busy",
        frame!("unknownframe/B-busy-classic-2.1.353-120x40"),
    ),
    (
        "ctx-draft",
        frame!("unknownframe/B-draft-classic-2.1.353-120x40"),
    ),
];

/// Draws `<dir>/frame` and redraws when it changes, keeps every typed byte in
/// `<dir>/typed`, and leaves once `<dir>/exit` is there.
const DRAW: &str = r#"use strict;
use warnings;
my ($dir) = @ARGV;
system('stty raw -echo') == 0 or die 'stty raw';
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
my $shown = '';
until (-e "$dir/exit") {
    if (open(my $in, '<:raw', "$dir/frame")) {
        local $/;
        my $frame = <$in> // '';
        close($in);
        if ($frame ne $shown) {
            $shown = $frame;
            $frame =~ s/\n/\r\n/g;
            print "\e[H\e[2J$frame";
        }
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, my $typed, 4096);
    open(my $log, '>>:raw', "$dir/typed") or die "typed: $!";
    print $log $typed;
    close($log);
}
system('stty sane');
"#;

/// A `tmux` that names each pane read in `captures` beside itself, then runs
/// the real one.
const SHIM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($own) = $0 =~ m{^(.*)/[^/]*$};
if (grep { $_ eq 'capture-pane' } @ARGV) {
    open(my $log, '>>', "$own/captures") or die "captures: $!";
    print $log join(' ', @ARGV), "\n";
    close($log);
}
$ENV{PATH} = join(':', grep { $_ ne $own } split(/:/, $ENV{PATH}));
exec('tmux', @ARGV) or die "tmux: $!";
"#;

// ---------------------------------------------------------------------------
// frames
// ---------------------------------------------------------------------------

/// The one row of `frame` that contains `piece`.
fn row<'a>(frame: &'a str, piece: &str) -> &'a str {
    let mut rows = frame.lines().filter(|row| row.contains(piece));
    match (rows.next(), rows.next()) {
        (Some(row), None) => row,
        other => panic!("SETUP: one row with {piece:?}, not {other:?}"),
    }
}

/// `frame` whose counter row says `text`, ending where Claude Code ends it.
fn saying(frame: &str, text: &str) -> String {
    let native = row(frame, "auto-compact");
    let end = native.chars().count();
    edit_once(frame, native, &format!("{text:>end$}"))
}

/// `text` as its own row, in the column where the 80-column frames end it.
fn aligned(text: &str) -> String {
    format!("{text:>78}")
}

/// `frame` with `added` as rows of their own before its row `at`.
fn before(frame: &str, at: &str, added: &str) -> String {
    edit_once(frame, &format!("\n{at}\n"), &format!("\n{added}\n{at}\n"))
}

/// `frame` whose empty composer row reads `composer`.
fn drafting(frame: &str, composer: &str) -> String {
    let empty = frame.lines().rfind(|row| row.starts_with('❯'));
    let empty = empty.unwrap_or_else(|| panic!("SETUP: a composer"));
    edit_once(frame, &format!("\n{empty}\n"), &format!("\n{composer}\n"))
}

/// The rows as the eye sees them: no trailing blanks, no empty rows at the end.
fn seen(text: &str) -> String {
    let rows: Vec<&str> = text.lines().map(str::trim_end).collect();
    rows.join("\n").trim_end().to_owned()
}

// ---------------------------------------------------------------------------
// a private session, its stepped watchdog and the listing
// ---------------------------------------------------------------------------

/// Write `path` in one step, so no reader sees half of it.
#[track_caller]
fn put(path: &Path, text: &str) {
    let next = path.with_extension("next");
    let written = fs::write(&next, text).and_then(|()| fs::rename(&next, path));
    assert!(written.is_ok(), "{}: {written:?}", path.display());
}

struct Seat {
    name: String,
    slot: String,
    pane: String,
    dir: PathBuf,
}

impl Seat {
    /// Hand the fake its next frame, without the newline that would scroll it.
    fn pose(&self, frame: &str) {
        put(&self.dir.join("frame"), frame.trim_end_matches('\n'));
    }
}

/// The running watchdog, one verdict cycle a step. It ends with this value, so
/// before the server of the board it was started from.
struct Watch {
    steps: Stepper,
    _daemon: OwnedChild,
}

impl Watch {
    fn step(&mut self) {
        self.steps.step();
    }
}

struct Board {
    rig: Rig,
    seats: usize,
}

impl Board {
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        let config = rig.scratch.join("config");
        let text = fs::read_to_string(&config).unwrap_or_default();
        put(
            &config,
            &edit_once(&text, "[workspace]\n", "[workspace]\nquota = off\n"),
        );
        put(&rig.scratch.join("draw.pl"), DRAW);
        let shim = rig.scratch.join("shim");
        assert!(fs::create_dir_all(&shim).is_ok(), "a shim folder");
        let shim = shim.join("tmux");
        put(&shim, SHIM);
        let runnable = fs::set_permissions(&shim, fs::Permissions::from_mode(0o755));
        assert!(runnable.is_ok(), "a runnable shim");
        crate::warm::script(&shim);
        for tool in ["claude", "codex"] {
            crate::warm::perl(&rig.scratch.join("tools").join(tool));
        }
        // The ownership evidence a launch leaves: without it a listing cannot
        // prove that the session is this state root's own.
        let root = rig.scratch.display().to_string();
        for (name, value) in [("AE_HOME", root.as_str()), ("AE_SESSION", "1")] {
            let set = rig.tmux(&["set-environment", "-t", &rig.session, name, value]);
            assert!(set.0, "{name}");
        }
        Self { rig, seats: 0 }
    }

    /// The core on this board's state alone, its tmux calls through the shim.
    fn core(&self) -> Runner {
        let shim = self.rig.scratch.join("shim");
        let mut runner = ae();
        runner
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.scratch)
            .env("CONFIG_FILE", self.rig.scratch.join("config"))
            .env("AE_NO_AUTOSTART", "1")
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &self.rig.sock)
            .env(
                "PATH",
                format!("{}:{}", shim.display(), crate::cli::shadowed_path()),
            );
        runner
    }

    /// A recorded seat whose `tool` runs in its pane's shell and draws `frame`.
    /// The launch id is what lets the watchdog hold the seat's identity.
    fn seat(&mut self, name: &str, tool: &str, frame: &str) -> Seat {
        let slot = format!("worker.{}", self.seats);
        self.seats += 1;
        self.rig.seat_rows(&slot, name, tool, tool);
        let mut meta = self.rig.meta();
        let _ = writeln!(
            meta,
            "launch_id.{slot}=22222222-2222-4222-8222-{:012}",
            self.seats
        );
        put(&self.rig.dir.join("meta"), &meta);
        let dir = self.rig.scratch.join("seats").join(name);
        assert!(fs::create_dir_all(&dir).is_ok(), "a seat folder");
        let seat = Seat {
            name: name.to_owned(),
            pane: self.rig.new_pane(&slot, name),
            slot,
            dir,
        };
        seat.pose(frame);
        let line = format!(
            "{} {} {}",
            self.rig.scratch.join("tools").join(tool).display(),
            self.rig.scratch.join("draw.pl").display(),
            seat.dir.display()
        );
        let typed = self
            .rig
            .tmux(&["send-keys", "-t", &seat.pane, &line, "Enter"]);
        assert!(typed.0, "the tool line of {name}");
        self.drawn(&seat, frame);
        self.forget(&seat);
        seat
    }

    /// Draw `frame` over what the pane shows, which tmux keeps in the history.
    fn draw(&self, seat: &Seat, frame: &str) {
        seat.pose(frame);
        self.drawn(seat, frame);
    }

    /// [`Board::draw`] with nothing left above it for the watchdog to read.
    fn show(&self, seat: &Seat, frame: &str) {
        self.draw(seat, frame);
        self.forget(seat);
    }

    fn forget(&self, seat: &Seat) {
        let cleared = self.rig.tmux(&["clear-history", "-t", &seat.pane]);
        assert!(cleared.0, "the history of {}", seat.name);
    }

    /// Wait until the pane shows `frame`; a taller one has scrolled its head off.
    fn drawn(&self, seat: &Seat, frame: &str) {
        let want = seen(frame);
        let deadline = Instant::now() + PANE_WAIT;
        loop {
            let shown = seen(&self.rig.capture(&seat.pane));
            if !shown.is_empty() && want.ends_with(&shown) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "SETUP: {} never drew its frame:\n{shown}",
                seat.name
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Start the real watchdog and wait for its first verdict cycle.
    fn watch(&self, channel: &str) -> Watch {
        let log = fs::File::create(self.rig.scratch.join("watch.err"))
            .unwrap_or_else(|why| panic!("SETUP: the daemon's log: {why}"));
        let child = self
            .core()
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&self.rig.dir)
            .args(["--interval", INTERVAL, "--step-channel", channel])
            .args(["--idle-nudge-secs", "0", "--stale-secs", "3600"])
            .args(["--tg-supervise-secs", "0"])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap_or_else(|why| panic!("SETUP: the stepped watchdog: {why}"));
        let mut steps = Stepper::new(&self.rig.sock, channel);
        steps.ready();
        Watch {
            steps,
            _daemon: child,
        }
    }

    /// Every pane read so far, the daemon's and the listing's, in order.
    fn captures(&self) -> Vec<String> {
        let log = self.rig.scratch.join("shim/captures");
        let text = fs::read_to_string(log).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// The roster fact exactly as the watchdog published it.
    fn raw(&self) -> String {
        let session = self.rig.session.as_str();
        let (ok, raw) = self
            .rig
            .tmux(&["show-options", "-qv", "-t", session, "@ae_agents"]);
        assert!(ok && !raw.trim().is_empty(), "SETUP: a published roster");
        raw.trim_end_matches('\n').to_owned()
    }

    /// The roster fact without its epoch, the one field two cycles may differ in.
    fn timeless(&self) -> String {
        let raw = self.raw();
        raw.replacen(epoch_of(&raw), "EPOCH", 1)
    }

    fn publish(&self, fact: &str) {
        let session = self.rig.session.as_str();
        let set = self
            .rig
            .tmux(&["set-option", "-t", session, "@ae_agents", fact]);
        assert!(set.0, "SETUP: a hand-set roster");
    }

    fn answer(&self, words: &[&str]) -> String {
        let out = self
            .core()
            .args(words)
            .output()
            .unwrap_or_else(|why| panic!("{words:?} runs: {why}"));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{words:?}: {err}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn list(&self) -> Listing {
        let table = self.answer(&["list", "--all"]);
        let digest = self.answer(&["list", "--all", "--json"]);
        let document = ae::json::parse(digest.trim_end())
            .unwrap_or_else(|why| panic!("the digest parses: {why:?}\n{digest}"));
        let Some(Value::Arr(sessions)) = document.get("sessions") else {
            panic!("sessions[] missing: {digest}");
        };
        let own = sessions
            .iter()
            .find(|entry| entry.get_str("name") == Some(self.rig.session.as_str()));
        Listing {
            table,
            session: own
                .cloned()
                .unwrap_or_else(|| panic!("this board's session missing: {digest}")),
        }
    }

    /// Each seat shows exactly this counter in both renderings. A silent seat
    /// must still be proven by the roster, so silence is the evidence's and not
    /// a lost join's.
    #[track_caller]
    fn assert_counters(&self, want: &[(&Seat, Option<&str>)]) {
        let listing = self.list();
        let mut wrong = String::new();
        for (seat, want) in want {
            let got = listing.counter(&seat.name);
            let client = agent(&listing.session, &seat.name).get_str("client");
            if got != both(*want) || matches!(client, None | Some("unknown")) {
                let _ = writeln!(
                    wrong,
                    "{}: (table, json) {got:?}, want {want:?}, client {client:?}",
                    seat.name
                );
            }
        }
        assert!(wrong.is_empty(), "\n{wrong}\n{}", listing.table);
    }
}

/// The epoch field of a published roster: a time the daemon read just now.
fn epoch_of(raw: &str) -> &str {
    let epoch = raw.split(';').nth(1).unwrap_or_default();
    let age = epoch
        .parse::<i64>()
        .map(|epoch| Timestamp::now().epoch() - epoch);
    assert!(
        matches!(age, Ok(0..=600)),
        "SETUP: the roster's second field is its epoch: {raw}"
    );
    epoch
}

/// The counter of one seat as (table row, JSON member).
type Shown = (Option<String>, Option<String>);

fn both(counter: Option<&str>) -> Shown {
    let counter = counter.map(str::to_owned);
    (counter.clone(), counter)
}

struct Listing {
    table: String,
    session: Value,
}

impl Listing {
    #[track_caller]
    fn counter(&self, name: &str) -> Shown {
        shown(&self.table, agent(&self.session, name), name)
    }
}

/// What the table row and the JSON entry of the seat `name` say.
#[track_caller]
fn shown(table: &str, entry: &Value, name: &str) -> Shown {
    let row = table
        .lines()
        .find(|row| row.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no row of {name}:\n{table}"));
    // A member that is there must be a string: `null` is not silence.
    let member = entry.get("auto_compact").map(|value| {
        value
            .as_str()
            .map_or_else(|| format!("no string: {}", value.render()), str::to_owned)
    });
    (in_row(row), member)
}

/// The counter of a table row in its blank-bounded words, so `98%` never reads
/// as `8%`, or what is wrong with it.
fn in_row(row: &str) -> Option<String> {
    let words: Vec<&str> = row.split_whitespace().collect();
    let mut found = (0..words.len()).filter(|at| words[*at].contains("auto-compact"));
    let at = found.next()?;
    if found.next().is_some() {
        return Some(format!("two counters: {row}"));
    }
    Some(if at >= 2 && words[at - 1] == "until" {
        format!("{} until {}", words[at - 2], words[at])
    } else {
        format!("{} {}", words[at], words.get(at + 1).unwrap_or(&""))
    })
}

/// Whether `counter` is one Claude Code can draw.
fn canonical(counter: &str) -> bool {
    counter == NEXT
        || counter
            .strip_suffix("% until auto-compact")
            .is_some_and(|share| (0..=100).any(|native| native.to_string() == share))
}

// ---------------------------------------------------------------------------
// the reading
// ---------------------------------------------------------------------------

#[test]
fn autocompact_a_native_counter_is_listed_word_for_word() {
    let mut board = Board::new("acm");
    let mut want: Vec<(Seat, Option<String>)> = Vec::new();
    for (name, frame, value) in MEASURED {
        want.push((board.seat(name, "claude", frame), Some(value.to_owned())));
    }
    // No threshold: the lowest and the highest native value show alike.
    for share in [0, 1, 42, 99, 100] {
        let value = format!("{share}% until auto-compact");
        for (place, frame) in [("above", ABOVE), ("below", BELOW)] {
            let seat = board.seat(
                &format!("{place}-{share}"),
                "claude",
                &saying(frame, &value),
            );
            want.push((seat, Some(value.clone())));
        }
    }
    for (name, frame) in PERCENTAGES {
        want.push((board.seat(name, "claude", frame), None));
    }
    // The other provider: its own context cell, and Claude's very frame.
    want.push((board.seat("codex-own", "codex", CODEX), None));
    want.push((board.seat("codex-copy", "codex", ABOVE), None));
    let shared = board.seat("shared", "claude", SHARED);
    let _steps = board.watch("acm-steps");

    // A counter that shares the status row may stay unknown, never differ.
    let wide = board.list().counter(&shared.name);
    assert!(wide == both(None) || wide == both(Some(NINE)), "{wide:?}");
    let want: Vec<(&Seat, Option<&str>)> = want
        .iter()
        .map(|(seat, value)| (seat, value.as_deref()))
        .collect();
    board.assert_counters(&want);
}

#[test]
fn autocompact_malformed_words_in_the_native_slot_stay_silent() {
    let mut board = Board::new("acw");
    let broken = [
        "101% until auto-compact",
        "999% until auto-compact",
        "18446744073709551625% until auto-compact",
        "09% until auto-compact",
        "00% until auto-compact",
        "-9% until auto-compact",
        "+9% until auto-compact",
        "9.5% until auto-compact",
        "9 % until auto-compact",
        "% until auto-compact",
        "\u{669}% until auto-compact",
        "9% until auto-compaction",
        "9% until  auto-compact",
        "9% Until auto-compact",
        "9% until auto-compact.",
        "auto-compact",
        "auto-compact soon",
        "auto-compact  next",
        "Context left until auto-compact: 9%",
    ];
    let seats: Vec<Seat> = broken
        .iter()
        .enumerate()
        .map(|(at, text)| board.seat(&format!("broken-{at}"), "claude", &saying(ABOVE, text)))
        .collect();
    let native = board.seat("native", "claude", ABOVE);
    let _steps = board.watch("acw-steps");

    let mut want: Vec<(&Seat, Option<&str>)> = seats.iter().map(|seat| (seat, None)).collect();
    // The same cycle reads the native words, so the silence above is a verdict.
    want.push((&native, Some(NINE)));
    board.assert_counters(&want);
}

/// Copies outside the measured slot of the current composer.
fn misplaced() -> Vec<(&'static str, String)> {
    let clear = saying(ABOVE, "");
    let native = row(ABOVE, "auto-compact");
    let title = row(ABOVE, "Probe title words");
    let done = row(ABOVE, "Brewed for");
    let status = row(ABOVE, "🧠");
    let copy = aligned(NINE);
    let old_box = &ABOVE[ABOVE.find(native).unwrap_or_default()..];
    let rule = "─".repeat(80);
    vec![
        ("transcript", before(&clear, done, &copy)),
        ("one-row-up", before(&clear, title, &format!("{copy}\n"))),
        ("left", before(&clear, title, &format!("  {NINE}"))),
        (
            "column-short",
            before(&clear, title, &format!("{NINE:>77}")),
        ),
        ("column-over", before(&clear, title, &format!("{NINE:>79}"))),
        ("under-the-box", before(&clear, status, &copy)),
        ("older-box", format!("{old_box}\n{clear}")),
        ("draft", drafting(&clear, &format!("❯ {NINE}"))),
        ("draft-in-column", drafting(&clear, &format!("❯{NINE:>77}"))),
        (
            "draft-second-row",
            drafting(&clear, &format!("❯ a draft\n{copy}")),
        ),
        ("open-box", edit_once(ABOVE, &format!("\n{rule}\n"), "\n")),
        (
            "no-box",
            ABOVE[..ABOVE.find(title).unwrap_or_default()].to_owned(),
        ),
    ]
}

/// Both slots of one box taken: whichever is native, the pair proves nothing.
fn ambiguous() -> Vec<(&'static str, String)> {
    let title = row(BELOW, "Probe title words");
    let pair = |above: &str, below: &str| before(&saying(BELOW, below), title, &aligned(above));
    vec![
        ("pair-equal", pair(NINE, NINE)),
        ("pair-different", pair("42% until auto-compact", NINE)),
        ("pair-next", pair(NEXT, NINE)),
        ("hint-above", pair(HINT, NINE)),
        ("hint-below", pair(NINE, HINT)),
    ]
}

#[test]
fn autocompact_a_copy_or_a_second_slot_proves_nothing() {
    let mut board = Board::new("acc");
    let mut seats = Vec::new();
    for (name, frame) in misplaced().into_iter().chain(ambiguous()) {
        seats.push(board.seat(name, "claude", &frame));
    }
    // A copy never outvotes the native counter of the current composer.
    let done = row(ABOVE, "Brewed for");
    let copy = aligned("42% until auto-compact");
    let quoted = board.seat("quoted", "claude", &before(ABOVE, done, &copy));
    let drafted = drafting(ABOVE, "❯ 42% until auto-compact");
    let drafted = board.seat("drafted", "claude", &drafted);
    let _steps = board.watch("acc-steps");

    let mut want: Vec<(&Seat, Option<&str>)> = seats.iter().map(|seat| (seat, None)).collect();
    want.push((&quoted, Some(NINE)));
    want.push((&drafted, Some(NINE)));
    board.assert_counters(&want);
}

// ---------------------------------------------------------------------------
// the cycle
// ---------------------------------------------------------------------------

#[test]
fn autocompact_each_cycle_replaces_or_clears_the_counter_while_the_model_is_held() {
    let mut board = Board::new("ach");
    let seat = board.seat("scout", "claude", ABOVE);
    let mut steps = board.watch("ach-steps");
    let held = |board: &Board| {
        assert_eq!(
            live(agent(&board.list().session, "scout")),
            triple("claude", "Haiku 5.5", "medium"),
            "SETUP: the seat's identity stands"
        );
    };
    held(&board);
    board.assert_counters(&[(&seat, Some(NINE))]);

    // No composer in sight: the identity is held, the counter is not.
    board.show(&seat, "⏺ [16:48] ok\n\n  a screen without a composer");
    steps.step();
    held(&board);
    board.assert_counters(&[(&seat, None)]);

    for (frame, want) in [
        (saying(ABOVE, EIGHT), Some(EIGHT)),
        (saying(ABOVE, ""), None),
        (saying(ABOVE, NEXT), Some(NEXT)),
        (saying(ABOVE, "101% until auto-compact"), None),
        (BELOW.to_owned(), Some(NINE)),
    ] {
        board.show(&seat, &frame);
        steps.step();
        board.assert_counters(&[(&seat, want)]);
    }

    // The old box and its counter scrolled off, still among the rows a cycle
    // reads: the current composer has none.
    board.show(&seat, ABOVE);
    board.draw(&seat, &saying(ABOVE, ""));
    let rows = board
        .rig
        .tmux(&["capture-pane", "-p", "-S", "-40", "-t", &seat.pane])
        .1;
    assert!(rows.contains(NINE), "SETUP: the old box is history: {rows}");
    steps.step();
    board.assert_counters(&[(&seat, None)]);
}

#[test]
fn autocompact_changes_only_the_display_and_reads_no_pane_twice() {
    let mut board = Board::new("acd");
    let seat = board.seat("scout", "claude", ABOVE);
    let twin = board.seat("twin", "claude", &saying(ABOVE, ""));
    let mut steps = board.watch("acd-steps");

    let earlier = board.captures().len();
    steps.step();
    let cycle = board.captures().split_off(earlier);
    let reads = |seat: &Seat| -> Vec<String> {
        let own = cycle
            .iter()
            .filter(|call| call.split(' ').any(|word| word == seat.pane));
        own.map(|call| call.replace(&seat.pane, "PANE")).collect()
    };
    assert_eq!(reads(&seat).len(), 1, "one read a cycle: {cycle:#?}");
    assert_eq!(reads(&seat), reads(&twin), "the same read as its twin");

    let earlier = board.captures().len();
    let listing = board.list();
    assert_eq!(board.captures().len(), earlier, "ae list reads no pane");

    // Two seats that differ in the counter alone agree on everything else.
    let rest = |seat: &Seat| -> Vec<(String, String)> {
        let Value::Obj(members) = agent(&listing.session, &seat.name) else {
            panic!("an agent object: {}", listing.session.render());
        };
        let own = ["ref", "name", "slot", "pane", "auto_compact"];
        members
            .iter()
            .filter(|(key, _)| !own.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.render()))
            .collect()
    };
    assert_eq!(rest(&seat), rest(&twin), "every other member");
    for option in ["@ae_pane_state", "@ae_pane_accent"] {
        let drawn = |seat: &Seat| {
            board
                .rig
                .tmux(&["show-options", "-pqv", "-t", &seat.pane, option])
        };
        assert_eq!(drawn(&seat), drawn(&twin), "{option}");
    }
    // `background_task` is the documented last member, with and without it.
    for seat in [&seat, &twin] {
        let members = keys(agent(&listing.session, &seat.name));
        assert_eq!(members.last(), Some(&"background_task"), "{members:?}");
        assert!(!seat.dir.join("typed").exists(), "nothing is typed");
    }
    board.assert_counters(&[(&seat, Some(NINE)), (&twin, None)]);

    // The pane moves on between two cycles: the listing keeps the last cycle's
    // evidence, as every other cell does.
    board.show(&seat, &saying(ABOVE, EIGHT));
    board.assert_counters(&[(&seat, Some(NINE))]);
    steps.step();
    board.assert_counters(&[(&seat, Some(EIGHT))]);
}

// ---------------------------------------------------------------------------
// the roster fact
// ---------------------------------------------------------------------------

#[test]
fn autocompact_a_roster_without_a_counter_keeps_its_exact_bytes() {
    let mut board = Board::new("acb");
    let clear = saying(ABOVE, "");
    let seat = board.seat("scout", "claude", &clear);
    let mut steps = board.watch("acb-steps");
    let plain = format!(
        "v3;EPOCH;{INTERVAL};lead:fake-opencode:dead:{}:opencode::::;\
         scout:fake-claude:idle:{}:claude:Haiku 5.5:medium::",
        board.rig.main_pane, seat.pane
    );
    assert_eq!(board.timeless(), plain);

    board.show(&seat, ABOVE);
    steps.step();
    board.assert_counters(&[(&seat, Some(NINE))]);

    board.show(&seat, &clear);
    steps.step();
    assert_eq!(board.timeless(), plain, "the bytes come back");
}

/// `meta` plus recorded seats without a pane that add exactly `bytes` to a v3
/// roster: each costs its name and the fixed text around it.
fn filled(meta: &str, bytes: usize) -> String {
    let around = ";:fake-claude:dead::claude::::".len();
    let seats = bytes.div_ceil(around + 64);
    let letters = bytes - seats * around;
    let mut text = meta.to_owned();
    for at in 0..seats {
        let width = letters / seats + usize::from(at < letters % seats);
        let name = format!("p{at:02}");
        let slot = format!("worker.{}", at + 10);
        let _ = write!(
            text,
            "seat.{slot}={name:x<width$}\nprofile.{slot}=fake-claude\nagent_bin.{slot}=claude\n"
        );
    }
    text
}

#[test]
fn autocompact_a_full_roster_drops_the_counter_and_nothing_else() {
    let mut board = Board::new("acf");
    let clear = saying(ABOVE, "");
    let seat = board.seat("scout", "claude", &clear);
    let mut steps = board.watch("acf-steps");
    let meta = board.rig.meta();
    let bare = board.raw().len();

    // Not one byte is free, then one byte too many: the roster is what it is
    // without a counter, on the full rung and on the rung without efforts.
    for (bytes, cells) in [
        (ROSTER_BYTES, ":claude:Haiku 5.5:medium::;"),
        (ROSTER_BYTES + 1, ":claude:Haiku 5.5:::;"),
    ] {
        put(&board.rig.dir.join("meta"), &filled(&meta, bytes - bare));
        board.show(&seat, &clear);
        steps.step();
        let without = board.timeless();
        let effort = "medium".len() * usize::from(bytes > ROSTER_BYTES);
        assert_eq!(board.raw().len(), bytes - effort, "SETUP: {without}");
        assert!(without.starts_with("v3;") && without.contains(cells));
        board.show(&seat, ABOVE);
        steps.step();
        assert_eq!(board.timeless(), without, "at {bytes} bytes");
        assert_eq!(board.list().counter(&seat.name), both(None));
    }

    // With room again the counter shows, and it costs no other cell.
    put(
        &board.rig.dir.join("meta"),
        &filled(&meta, ROSTER_BYTES - 400 - bare),
    );
    steps.step();
    assert!(board.raw().len() <= ROSTER_BYTES, "{}", board.raw());
    assert_eq!(
        live(agent(&board.list().session, &seat.name)),
        triple("claude", "Haiku 5.5", "medium")
    );
    board.assert_counters(&[(&seat, Some(NINE))]);
}

#[test]
fn autocompact_a_stale_unjoined_or_stopped_seat_is_silent() {
    let mut board = Board::new("acs");
    let seat = board.seat("scout", "claude", ABOVE);
    let other = board.seat("other", "claude", ABOVE);
    let _steps = board.watch("acs-steps");
    let fact = board.raw();
    let meta = board.rig.meta();
    let silent = |why: &str| {
        assert_eq!(board.list().counter(&seat.name), both(None), "{why}");
    };

    // Stale: older than two of its own intervals. A younger one still counts.
    let epoch = epoch_of(&fact);
    let aged = |secs: i64| {
        let then = Timestamp::now().epoch() - secs;
        fact.replacen(epoch, &then.to_string(), 1)
    };
    board.publish(&aged(121));
    silent("a stale roster");

    // Unjoined: another recorded profile, then a second pane of the slot.
    board.publish(&aged(0));
    let profile = format!("profile.{}=fake-claude\n", seat.slot);
    let moved = format!("profile.{}=fake-codex\n", seat.slot);
    let record = board.rig.dir.join("meta");
    put(&record, &edit_once(&meta, &profile, &moved));
    silent("a seat on another profile");
    put(&record, &meta);
    let double = board.rig.new_pane(&seat.slot, &seat.name);
    silent("a slot on two panes");
    assert!(board.rig.tmux(&["kill-pane", "-t", &double]).0);

    // Each of those was the only reason: the same roster shows both seats.
    board.publish(&aged(60));
    board.assert_counters(&[(&seat, Some(NINE)), (&other, Some(NINE))]);

    // The tool left after the cycle: its roster entry is fresh and still joins.
    put(&seat.dir.join("exit"), "");
    let deadline = Instant::now() + PANE_WAIT;
    pane_command(|args| board.rig.tmux(args), &seat.pane, deadline, is_shell);
    board.publish(&aged(0));
    let listing = board.list();
    let left = agent(&listing.session, &seat.name).get("alive");
    assert_eq!(left, Some(&Value::Bool(false)), "SETUP: the tool left");
    assert_eq!(listing.counter(&seat.name), both(None), "a seat that left");
    assert_eq!(listing.counter(&other.name), both(Some(NINE)));

    // The whole session stopped, on a server that lives on to prove it.
    let keep = board
        .rig
        .tmux(&["new-session", "-d", "-s", "keep", "exec sleep 300"]);
    assert!(keep.0, "SETUP: a second session");
    let ended = board.rig.tmux(&["kill-session", "-t", &board.rig.session]);
    assert!(ended.0, "SETUP: the session ends");
    let listing = board.list();
    let status = listing.session.get_str("status");
    assert_eq!(status, Some("stopped"), "SETUP: {}", listing.table);
    assert_eq!(listing.counter(&other.name), both(None), "a stopped seat");
}

/// What both renderings say of the seat `scout` when `ae list` joins `fact`,
/// and the JSON entry itself.
fn joined(status: Status, meta: &str, fact: &str, id: &str, now: i64) -> (Shown, Value) {
    let roster = roster(meta);
    let slot = roster.iter().find(|seat| seat.name == "scout");
    let slot = slot.map_or("", |seat| seat.slot.as_str());
    let mut entry = session(status, &roster, &[]);
    let panes = [pane(id, slot, "scout")];
    let now = Timestamp::from_epoch(now);
    ae::session::enrich_list_json(&mut entry, &roster, Some(fact), Some(&panes), now);
    let table = ae::listing::table_at(&[&entry], now);
    let digest = entry.to_json();
    let member = agent(&digest, "scout").clone();
    (shown(&table, &member, "scout"), member)
}

#[test]
fn autocompact_a_damaged_roster_shows_a_native_counter_or_none() {
    let mut board = Board::new("acr");
    let seat = board.seat("scout", "claude", ABOVE);
    let _steps = board.watch("acr-steps");
    let fact = board.raw();
    let meta = board.rig.meta();
    let now = Timestamp::now().epoch();
    let listed = |status, fact: &str| joined(status, &meta, fact, &seat.pane, now).0;

    let mut damaged = Vec::new();
    for at in 0..fact.len() {
        let (head, tail) = fact.split_at(at);
        damaged.push(head.to_owned());
        damaged.push(format!("{head}{}", &tail[1..]));
        damaged.push(format!("{head}{}{tail}", &tail[..1]));
        for byte in "059n:;% -.|#\u{1b}\u{fc}".chars() {
            damaged.push(format!("{head}{byte}{}", &tail[1..]));
        }
    }
    for fact in &damaged {
        let (table, member) = listed(Status::Running, fact);
        assert_eq!(table, member, "the two renderings agree on {fact:?}");
        assert!(
            member.as_deref().is_none_or(canonical),
            "{member:?} from {fact:?}"
        );
    }
    // The fact as published: only a running session has the counter.
    assert_eq!(listed(Status::Stopped, &fact), both(None));
    assert_eq!(listed(Status::Unknown, &fact), both(None));
    assert_eq!(listed(Status::Running, &fact), both(Some(NINE)));
}

#[test]
fn autocompact_older_rosters_read_as_before_and_carry_no_counter() {
    let meta = "seat.main=scout\nprofile.main=cl\nagent_bin.main=claude\n";
    let unknown = triple("unknown", "unknown", "unknown");
    for (fact, want) in [
        ("v1;2000000;60;scout:cl:idle:%1", unknown),
        (
            "v2;2000000;60;scout:cl:idle:%1:claude:Haiku 5.5:medium:",
            triple("claude", "Haiku 5.5", "medium"),
        ),
        (
            "v3;2000000;60;scout:cl:idle:%1:claude:Haiku 5.5:medium::1",
            triple("claude", "Haiku 5.5", "medium"),
        ),
        // A model cell is free text: these words there are a model's name.
        (
            "v3;2000000;60;scout:cl:idle:%1:claude:9% until auto-compact:::",
            triple("claude", NINE, "unknown"),
        ),
    ] {
        let (counter, member) = joined(Status::Running, meta, fact, "%1", 2_000_000);
        assert_eq!(counter, both(None), "{fact}");
        assert_eq!(live(&member), want, "{fact}");
        let task = fact.ends_with(":1");
        assert_eq!(member.get("background_task"), Some(&Value::Bool(task)));
    }
}
