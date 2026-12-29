//! FROZEN ACCEPTANCE (upgcut): whatever ends a watchdog does not cut its delivery in half.
//!
//! On 28 December 2026 an `ae upgrade` stopped a watchdog that had just pasted a nudge and had not
//! pressed Enter yet. The text stayed in the box, and every later delivery to that seat was refused
//! as busy until a person cleaned up. The rulings:
//!
//! * A. A stop, an upgrade and a rename let a delivery of this watchdog that has pasted finish its
//!   submit. The wait is bounded. At the bound they go on, and one line says that the delivery to
//!   the named seat "may have been cut". The guard covers the whole delivery, so a delivery that
//!   still waits for a busy seat holds a stop up to the same bound. A stop with no delivery of this
//!   watchdog in progress does not pause.
//! * B. No delivery starts between that wait and the kill.
//! * C. Nobody presses Enter on text of a person.
//!
//! Each world is a private tmux server with the real binary as the watchdog in its own pane and as
//! its `send` helper. The window between a paste and its Enter is not timed. The fake client takes
//! the paste and draws nothing until the test lets it, so the delivery waits for its text to appear
//! before it presses Enter. For a short text, a `tmux` before the real one holds the paste instead.
//! The test lets go once the run under test is over, as on the base, or has stopped calling tmux,
//! which is how it shows that it waits.
//!
//! The review of the first product change added six tests: the bound rename, the auto reseat
//! notice, a stop that fails, a stop that hangs, and the files of the change when they are
//! unusable. Only those last two tests know a name of the approved plan: its two locks and its seat
//! hint. The second review added the words after a move that are left in the box.
//!
//! RED on `733edc319`: every `..._be_sent` test (the text is left in the box), every
//! `..._may_have_cut` test (no such line), `no_delivery_starts_while_the_stop_is_at_its_kill` (the
//! due brief is delivered) and `a_stop_that_cannot_use_its_lock_says_so_and_goes_on` (it says
//! nothing). GREEN there, as guards on the change: the other six.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures build a private world, read its files and fail on setup errors"
)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::cli::{OwnedChild, Runner, bounded};
use super::renametell_routing_spec::{A, B, CEILING, Rig};
use super::support::edit_once;

const SESSION: &str = "s";
const LEAD: &str = "lead";
const SEAT: &str = "colead";
const SLOT: &str = "worker.0";
const STOP: [&str; 3] = ["watchdog", "stop", SESSION];
const STOPPED: &str = "Watchdog stopped.";
const CUT: &str = "may have been cut";
const DRAFT: &str = "my own draft";
const BESIDE: &str = " and my own words";
const SHORT: &str = "build the thing";
/// What the lead is owed once the colead's pane is gone.
const DEAD: &str = "colead is DEAD";
/// How the pointer to the long brief reads, and no other text a watchdog sends.
const POINTER: &str = "[spawn-worker.0] LONG BODY";

/// What the orchestrator is told after its move to another model.
const CONTINUATION: &str = "Restore your state first";

/// The version the upgrade under test moves the session to.
const NEW: &str = "2026.99.1";

/// The approved plan's files in the session directory: the two locks, and the seat a delivery is for.
const LOCKS: [&str; 2] = [".watchdog.admission.lock", ".watchdog.delivery.lock"];
const HINT: &str = ".watchdog.delivery";

/// Auto reseat at once, with no row for the one profile of the seats.
const AUTO_RESEAT: &str =
    "auto_reseat = on\nauto_reseat_grace_secs = 0\n[auto_reseat]\nother = fake\n";

const POLL: Duration = Duration::from_millis(25);

/// A run that has made no tmux call for this long waits. Between two calls a stop at most lists one
/// process.
const QUIET: Duration = Duration::from_millis(500);

/// A run that goes on this long after its first call counts as waiting too, so a wait that reads
/// tmux is seen as one. Both leave most of the approved 6.2 s to the delivery.
const LONG_RUN: Duration = Duration::from_secs(3);

/// How long the upgrade has for its kill after it published the new core. It runs in this process,
/// so no shim can tell when it waits.
const UPGRADE_KILLS: Duration = Duration::from_secs(2);

/// More than the approved wait of 6.2 s and the rest of a stop on a loaded machine, and less than
/// the 30 s after which the held delivery would end by itself.
const BOUNDED: Duration = Duration::from_secs(20);

/// A stop with nothing to wait for makes no pause this long between two tmux calls.
const PAUSE: f64 = 2.0;

/// What the fake client does with a finished paste. While `<receipt>.hold` stands it draws nothing
/// and reads nothing. `<receipt>.beside` makes a person type next to a held paste. With
/// `<receipt>.limit` its transcript shows a session limit. While `<receipt>.deaf` stands it ignores
/// Enter, and it draws its box as the real client does: under a rule, each line in a row of its
/// own.
const TAKE: &str = r#"
sub mark { open(my $f, '>', "$out.$_[0]") or die; close($f) or die; }
sub take {
    my $held = -e "$out.hold";
    mark('pasted') if $held;
    select(undef, undef, undef, 0.02) while -e "$out.hold";
    if ($held && open(my $words, '<:raw', "$out.beside")) { local $/; $buf .= <$words>; }
    draw($buf);
    mark('drawn') if $held;
}
sub rows {
    my ($text) = @_;
    my $next = -e "$out.deaf" ? "\r\n  " : ' ';
    $text =~ s/[\r\n]/$next/g;
    return $text;
}
sub transcript {
    my $last = -e "$out.limit" ? "  \xe2\x8e\xbf  You've hit your session limit" : 'fake transcript';
    return -e "$out.deaf" ? "$last\r\n$border" : $last;
}
"#;

/// A `tmux` before the real one. It notes the time of each call. While `<verb>.hold` stands, it
/// holds a `kill-pane` before the real call and a `paste-buffer` after it, and says so in
/// `<verb>.reached`. With `<verb>.refuse` that kill then fails.
const SHIM: &str = r#"#!/usr/bin/perl
use strict; use warnings; use Time::HiRes qw(time);
my ($dir, $real) = @ENV{qw(UPGCUT_DIR UPGCUT_TMUX)};
my ($verb) = grep { /\A(?:kill-pane|paste-buffer)\z/ } @ARGV;
$verb //= 'other';
open(my $calls, '>>', "$dir/calls") or die "calls: $!";
printf $calls "%.3f\n", time();
close($calls) or die "calls: $!";
sub held {
    open(my $mark, '>', "$dir/$verb.reached") or die "mark: $!";
    close($mark) or die "mark: $!";
    select(undef, undef, undef, 0.02) while -e "$dir/$verb.hold";
}
if (-e "$dir/$verb.hold") {
    if ($verb eq 'paste-buffer') {
        my $status = system {$real} $real, @ARGV;
        held();
        exit($status == 0 ? 0 : 1);
    }
    held();
    exit 1 if -e "$dir/$verb.refuse";
}
exec {$real} $real, @ARGV;
die "tmux: $!";
"#;

struct Shim {
    dir: PathBuf,
    path: OsString,
    real: PathBuf,
}

impl Shim {
    fn new(rig: &Rig, name: &str) -> Self {
        let dir = rig.scratch.join(name);
        fs::create_dir(&dir).expect("SETUP: the shim's directory");
        let script = dir.join("tmux");
        fs::write(&script, SHIM).expect("SETUP: the shim");
        let runs = fs::Permissions::from_mode(0o755);
        fs::set_permissions(&script, runs).expect("SETUP: an executable shim");
        let own = rig
            .command(None)
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value)
            .expect("SETUP: an isolated PATH")
            .to_owned();
        let real = std::env::split_paths(&own)
            .map(|at| at.join("tmux"))
            .find(|at| at.is_file())
            .expect("SETUP: a real tmux");
        let mut dirs = vec![dir.clone()];
        dirs.extend(std::env::split_paths(&own));
        let path = std::env::join_paths(dirs).expect("SETUP: a PATH");
        Self { dir, path, real }
    }

    /// Stand before the tmux calls of `command`.
    fn before(&self, command: &mut Runner) {
        command
            .env("PATH", &self.path)
            .env("UPGCUT_DIR", &self.dir)
            .env("UPGCUT_TMUX", &self.real);
    }

    fn hold(&self, verb: &str) {
        fs::write(self.dir.join(format!("{verb}.hold")), "").expect("SETUP: hold a call");
    }

    fn refuse(&self, verb: &str) {
        fs::write(self.dir.join(format!("{verb}.refuse")), "").expect("SETUP: refuse a call");
    }

    fn reached(&self, verb: &str) -> bool {
        self.dir.join(format!("{verb}.reached")).exists()
    }

    fn let_go(&self, verb: &str) {
        fs::remove_file(self.dir.join(format!("{verb}.hold"))).expect("SETUP: a held call");
    }

    /// The time of each call so far, in seconds.
    fn calls(&self) -> Vec<f64> {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.parse().ok())
            .collect()
    }

    fn longest_pause(&self) -> f64 {
        self.calls()
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .fold(0.0, f64::max)
    }
}

/// How a run ended.
struct Ended {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ended {
    fn of(run: OwnedChild) -> Self {
        let output = bounded(run, CEILING).expect("the run under test never ended");
        Self {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn said(&self) -> String {
        format!("exit {:?}\n{}{}", self.code, self.out, self.err)
    }

    #[track_caller]
    fn went_through(&self) {
        let stopped = self.out.lines().any(|line| line == STOPPED);
        assert!(
            self.code == Some(0) && stopped,
            "the stop did not go through: {}",
            self.said()
        );
    }
}

/// The one line of `text` that says a delivery may have been cut, and it names `seat`.
#[track_caller]
fn names_the_cut(text: &str, seat: &str) {
    let lines: Vec<&str> = text.lines().filter(|line| line.contains(CUT)).collect();
    assert_eq!(lines.len(), 1, "one line says {CUT:?}: {text}");
    let mut words = lines[0].split(|at: char| !at.is_alphanumeric());
    assert!(words.any(|word| word == seat), "it names {seat}: {text}");
}

struct World {
    rig: Rig,
    main: String,
    peer: String,
}

impl World {
    /// Session `s` with `lead` and `colead` at empty boxes, and no watchdog yet.
    fn new(tag: &str) -> Self {
        Self::on(Rig::new(tag))
    }

    /// The same on a rig that a test has changed before any client starts.
    fn on(rig: Rig) -> Self {
        let agent = rig.scratch.join("claude");
        let fake = fs::read_to_string(&agent).expect("SETUP: the fake client");
        let drawn = "{ $pasting = 0; draw($buf); next; }";
        let fake = edit_once(&fake, drawn, "{ $pasting = 0; take(); next; }");
        let fake = edit_once(&fake, "fake transcript", "@{[transcript()]}");
        let fake = edit_once(&fake, r"$text =~ s/[\r\n]/ /g;", "$text = rows($text);");
        let enter = r"$buf =~ s/[\r\n]\z//;";
        let fake = edit_once(&fake, enter, &format!("{enter} next if -e \"$out.deaf\";"));
        fs::write(&agent, fake + TAKE).expect("SETUP: the client that can hold a paste");
        let [main, peer] = rig.create(SESSION, A);
        let world = Self { rig, main, peer };
        world.panes_get("AE_HOME", &world.rig.root);
        world.panes_get("CONFIG_FILE", &world.rig.config);
        world
    }

    /// Give every pane that starts from now on `key`.
    fn panes_get(&self, key: &str, value: &Path) {
        let value = value.display().to_string();
        self.rig.tmux(&["set-environment", "-g", key, &value]);
    }

    fn dir(&self) -> PathBuf {
        self.rig.dir(SESSION)
    }

    /// Start the real watchdog with one cycle each second.
    fn watch(&self) {
        self.watch_every("1", None);
    }

    /// Start it and let it begin a cycle.
    fn watch_a_cycle(&self) {
        let before = self.beat();
        self.watch();
        self.until("a first cycle", || self.beat() != before);
    }

    /// Start it with a cycle each `secs`, with nothing to say to an idle seat, and with `shim`
    /// before its tmux calls. A new pane takes its PATH from the tmux client that asks for it, and
    /// the rest from the server.
    fn watch_every(&self, secs: &str, shim: Option<&Shim>) {
        if let Some(shim) = shim {
            self.panes_get("UPGCUT_DIR", &shim.dir);
            self.panes_get("UPGCUT_TMUX", &shim.real);
        }
        let mut args = vec!["watchdog", "start", SESSION, "--", "--interval", secs];
        args.extend(["--stale-secs", "999999", "--idle-nudge-secs", "0"]);
        args.extend(["--tg-supervise-secs", "0"]);
        let started = Ended::of(self.start(shim, None, &args));
        let said = started.said();
        assert_eq!(started.code, Some(0), "SETUP: the watchdog: {said}");
    }

    /// The pane the watchdog runs in, while there is one.
    fn watchdog(&self) -> Option<String> {
        self.rig
            .tmux(&["list-panes", "-a", "-F", "#{@ae_agent} #{pane_id}"])
            .lines()
            .find_map(|line| line.strip_prefix("_watchdog "))
            .map(ToOwned::to_owned)
    }

    /// A fresh file at the top of every cycle, so a new identity is a cycle begun.
    fn beat(&self) -> Option<(u64, SystemTime)> {
        let meta = fs::metadata(ae::watchdog_glue::beat_path(&self.dir())).ok()?;
        Some((meta.ino(), meta.modified().ok()?))
    }

    /// Let the watchdog begin three more cycles, so at least two run from start to end. This ends
    /// early once `over` holds, and after ten seconds of a watchdog that stands still.
    fn three_cycles(&self, over: impl Fn() -> bool) {
        let (mut begun, mut beat, mut since) = (0, self.beat(), Instant::now());
        while begun < 3 && since.elapsed() < Duration::from_secs(10) && !over() {
            std::thread::sleep(POLL);
            let now = self.beat();
            if now != beat {
                (beat, since) = (now, Instant::now());
                begun += 1;
            }
        }
    }

    fn record(&self) -> PathBuf {
        self.dir().join(format!("brief-retry.{SLOT}.rec"))
    }

    /// Make a brief for `colead` due, in one step for a watchdog that reads meanwhile. Return the
    /// record.
    fn brief(&self, body: &str) -> String {
        let created = ae::time::Timestamp::now().epoch();
        let record = format!(
            "brief-retry 1\nslot={SLOT}\nreference=spawn-{SLOT}\npane={}\nlaunch_id=tok-peer\n\
             actor={LEAD}\nattempts=0\ncreated={created}\nphase=armed\nbody\n{body}",
            self.peer
        );
        let staged = self.rig.scratch.join("brief");
        fs::write(&staged, &record).expect("SETUP: a brief record");
        fs::rename(&staged, self.record()).expect("SETUP: a due brief");
        record
    }

    /// `<receipt>.<word>`, the marks between this test and the client of `seat`.
    fn mark(&self, seat: &str, word: &str) -> PathBuf {
        self.rig.receipt(A, seat).with_extension(word)
    }

    fn hold(&self, seat: &str) {
        fs::write(self.mark(seat, "hold"), "").expect("SETUP: a client that holds its paste");
    }

    fn until_pasted(&self, seat: &str) {
        self.until("a paste in the client's hands", || {
            self.mark(seat, "pasted").exists()
        });
    }

    /// Let the client draw what it was given.
    fn release(&self, seat: &str) {
        fs::remove_file(self.mark(seat, "hold")).expect("SETUP: a held client");
        self.until("the client to draw its paste", || {
            self.mark(seat, "drawn").exists()
        });
    }

    /// The incident's moment: the watchdog has pasted a brief for `colead`, too long for one paste
    /// and so sent as a pointer, and has not pressed Enter.
    fn with_a_pasted_brief(tag: &str) -> Self {
        let world = Self::new(tag);
        world.hold(SEAT);
        world.brief(&long());
        world.watch();
        world.until_pasted(SEAT);
        world
    }

    /// Start `ae <args>` behind `shim`, called from `pane`.
    fn start(&self, shim: Option<&Shim>, pane: Option<&str>, args: &[&str]) -> OwnedChild {
        let mut command = self.rig.command(pane);
        if let Some(shim) = shim {
            shim.before(&mut command);
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("SETUP: the ae binary")
    }

    /// Run `ae <args>` until it is over or waits, call `let_go`, and see it end.
    fn while_it_waits(&self, args: &[&str], let_go: impl FnOnce()) -> Ended {
        let shim = Shim::new(&self.rig, "run");
        let mut run = self.start(Some(&shim), None, args);
        self.until_it_waits(&shim, &mut run);
        let_go();
        Ended::of(run)
    }

    /// Wait until `run`, started behind `shim`, is over or waits.
    #[track_caller]
    fn until_it_waits(&self, shim: &Shim, run: &mut OwnedChild) {
        let (mut calls, mut last, mut first) = (0, Instant::now(), None);
        self.until("the run to end or to wait", || {
            run.try_wait().expect("SETUP: the run's state").is_some() || {
                let now = shim.calls().len();
                if now != calls {
                    (calls, last) = (now, Instant::now());
                    first.get_or_insert(last);
                }
                first.is_some_and(|at| last.elapsed() >= QUIET || at.elapsed() >= LONG_RUN)
            }
        });
    }

    /// Stop the watchdog in the middle of its first paste, a notice with `part` for the lead that
    /// is short enough to go as it is, and see that notice sent.
    #[track_caller]
    fn a_stop_lets_the_notice_be_sent(&self, part: &str) {
        let own = Shim::new(&self.rig, "own");
        own.hold("paste-buffer");
        self.watch_every("1", Some(&own));
        self.until("the watchdog's own paste", || own.reached("paste-buffer"));
        let stop = self.while_it_waits(&STOP, || own.let_go("paste-buffer"));
        let told = self.sent(LEAD, part);
        assert_eq!(
            told.len(),
            1,
            "the pasted notice was not sent once: {told:?}; the box holds {:?}\n{}",
            self.composer(&self.main),
            self.facts(SESSION)
        );
        for pane in [&self.main, &self.peer] {
            assert_eq!(self.composer(pane), "", "a notice was left in the box");
        }
        stop.went_through();
        assert!(!stop.said().contains(CUT), "no cut: {}", stop.said());
    }

    /// Replace the watchdog by `ae rename s t <more>` in the middle of a brief, and see it sent.
    #[track_caller]
    fn a_rename_lets_the_brief_be_sent(&self, more: &[&str]) {
        let mut args = vec!["rename", SESSION, "t"];
        args.extend(more);
        let rename = self.while_it_waits(&args, || self.release(SEAT));
        assert_eq!(rename.code, Some(0), "the rename: {}", rename.said());
        self.the_brief_was_sent("t");
        assert!(!rename.said().contains(CUT), "no cut: {}", rename.said());
    }

    /// Run the session step of `ae upgrade`, on the real binary as the new core.
    fn upgrade(&self) -> JoinHandle<Result<Vec<String>, String>> {
        let root = self.rig.root.clone();
        let core = PathBuf::from(env!("CARGO_BIN_EXE_ae"));
        std::thread::spawn(move || ae::migrate::onto(&root, &core, NEW))
    }

    /// The upgrade's notes, one a line, with the new watchdog running.
    #[track_caller]
    fn upgraded(run: JoinHandle<Result<Vec<String>, String>>) -> String {
        let notes = run
            .join()
            .expect("the upgrade panicked")
            .expect("the upgrade")
            .join("\n");
        let restarted = "restarted the watchdog of s on the new core";
        assert!(notes.contains(restarted), "no {restarted:?}: {notes}");
        notes
    }

    /// What the box of `pane` shows.
    #[track_caller]
    fn composer(&self, pane: &str) -> String {
        let screen = self.rig.tmux(&["capture-pane", "-p", "-t", pane]);
        let row = screen.lines().find_map(|line| line.strip_prefix('❯'));
        let row = row.unwrap_or_else(|| panic!("SETUP: no box in {screen}"));
        row.trim().to_owned()
    }

    /// The texts with `part` that were pasted to `seat` and sent with Enter.
    fn sent(&self, seat: &str, part: &str) -> Vec<String> {
        let mut texts = self.rig.received(A, seat);
        texts.retain(|text| text.contains(part));
        texts
    }

    /// The pasted brief went out whole: sent once, off the box, and booked as delivered.
    #[track_caller]
    fn the_brief_was_sent(&self, session: &str) {
        let sent = self.sent(SEAT, POINTER);
        assert_eq!(
            sent.len(),
            1,
            "the pasted brief was not sent once: {sent:?}; the box holds {:?}\n{}",
            self.composer(&self.peer),
            self.facts(session)
        );
        assert!(
            sent[0].ends_with("then begin ⟧-⟧"),
            "not the whole pointer: {sent:?}"
        );
        self.until("an empty box", || self.composer(&self.peer).is_empty());
        let events = self.events(session);
        let booked = |action: &str| events.matches(&format!("\"action\":\"{action}\"")).count();
        assert_eq!(
            (booked("brief-delivered"), booked("brief-gave-up")),
            (1, 0),
            "the brief is not booked as delivered: {events}"
        );
    }

    fn events(&self, session: &str) -> String {
        fs::read_to_string(self.rig.dir(session).join("events.jsonl")).unwrap_or_default()
    }

    /// What a failure needs: the journal and what the watchdog last said.
    fn facts(&self, session: &str) -> String {
        let said = self.watchdog().map_or_else(
            || "no watchdog".to_owned(),
            |pane| self.rig.tmux(&["capture-pane", "-p", "-J", "-t", &pane]),
        );
        format!("{}\nwatchdog: {}", self.events(session), said.trim())
    }

    /// Wait until `done`, and fail with the facts after a ceiling that only a hang reaches.
    #[track_caller]
    fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(
                since.elapsed() < CEILING,
                "waited in vain for {what}: {}",
                self.facts(SESSION)
            );
            std::thread::sleep(POLL);
        }
    }
}

/// A brief that does not fit one paste.
fn long() -> String {
    "build the thing\n".repeat(700)
}

// A, the incident. Kills: a kill between the paste and its Enter.
#[test]
fn a_stop_lets_the_brief_its_watchdog_has_pasted_be_sent() {
    let world = World::with_a_pasted_brief("ucstop");
    let stop = world.while_it_waits(&STOP, || world.release(SEAT));
    world.the_brief_was_sent(SESSION);
    stop.went_through();
    assert!(!stop.said().contains(CUT), "no cut: {}", stop.said());
    assert_eq!(world.watchdog(), None, "the watchdog outlived its stop");
    assert_eq!(ae::watchdog_glue::read_pid(&world.dir()), None);
}

// A. Kills: a wait in the `watchdog stop` verb alone.
#[test]
fn an_upgrade_lets_the_brief_the_old_watchdog_has_pasted_be_sent() {
    let world = World::with_a_pasted_brief("ucupgrade");
    let old = world.watchdog().expect("SETUP: a watchdog");
    let upgrade = world.upgrade();
    let moved = format!("ae_core_version={NEW}\n");
    world.until("the upgrade to publish the new core", || {
        let meta = fs::read_to_string(world.dir().join("meta")).unwrap_or_default();
        meta.contains(&moved)
    });
    let since = Instant::now();
    while since.elapsed() < UPGRADE_KILLS && world.watchdog().as_ref() == Some(&old) {
        std::thread::sleep(POLL);
    }
    world.release(SEAT);
    let notes = World::upgraded(upgrade);
    world.the_brief_was_sent(SESSION);
    assert!(!notes.contains(CUT), "no cut: {notes}");
}

// A. A rename replaces the watchdog without a stop. Kills: a wait that begins after the session
// directory has moved, when the delivery can no longer prove its seat and withholds its Enter.
#[test]
fn a_rename_lets_the_brief_the_old_watchdog_has_pasted_be_sent() {
    World::with_a_pasted_brief("ucrename").a_rename_lets_the_brief_be_sent(&[]);
}

// A. The bound rename has its own way to the new watchdog. Kills: a wait in the plain rename alone,
// and one that begins under the journal's lock, which the delivery needs before it can end.
#[test]
fn a_bound_rename_lets_the_brief_the_old_watchdog_has_pasted_be_sent() {
    World::with_a_pasted_brief("ucbind").a_rename_lets_the_brief_be_sent(&["--expect-uuid", A]);
}

// A. This notice is pasted by the watchdog process itself, not by its `send` helper. Kills: a guard
// around the helper alone.
#[test]
fn a_stop_lets_a_notice_the_watchdog_pastes_itself_be_sent() {
    let world = World::new("ucnotice");
    let block = ae::vendorblock::Record {
        tool: "claude".to_owned(),
        client: "claude".to_owned(),
        since: ae::time::Timestamp::now().epoch(),
        kind: ae::vendorblock::Kind::Billing,
        seat: LEAD.to_owned(),
        reason: "Billing verification failed".to_owned(),
        provider: None,
    };
    let written = ae::vendorblock::record_first(&world.rig.root, &block);
    assert!(written.expect("SETUP: a vendor block"), "SETUP: one block");
    world.a_stop_lets_the_notice_be_sent("vendor block:");
}

// A. The colead sits at its limit and no profile can take over, which the watchdog tells the lead
// through the `send` helper, on a way of its own. Kills: a guard around the common way alone.
#[test]
fn a_stop_lets_an_auto_reseat_notice_be_sent() {
    let rig = Rig::new("uclimit");
    let limit = rig.receipt(A, SEAT).with_extension("limit");
    fs::write(limit, "").expect("SETUP: a seat at its limit");
    let config = fs::read_to_string(&rig.config).expect("SETUP: the config");
    fs::write(&rig.config, config + AUTO_RESEAT).expect("SETUP: auto reseat");
    World::on(rig).a_stop_lets_the_notice_be_sent("auto reseat: no-candidate: colead");
}

// A, the bound. The client never draws, so only the bound ends the wait. Kills: a stop that waits
// for as long as the delivery takes, and one that cuts and says nothing.
#[test]
fn a_stop_names_the_seat_whose_pasted_brief_it_may_have_cut() {
    let world = World::with_a_pasted_brief("ucbound");
    let since = Instant::now();
    let stop = Ended::of(world.start(None, None, &STOP));
    let took = since.elapsed();
    names_the_cut(&stop.said(), SEAT);
    stop.went_through();
    assert_eq!(world.watchdog(), None, "the watchdog outlived its stop");
    assert!(took < BOUNDED, "the stop took {took:?}");
    let record = fs::read_to_string(world.record()).unwrap_or_default();
    assert!(
        record.contains("\nphase=pasting\n"),
        "the stop sat out the delivery's own end: {record:?}\n{}",
        world.facts(SESSION)
    );
}

// A, the bound. Kills: the line lost with the output of a stop that the upgrade runs itself.
#[test]
fn an_upgrade_names_the_seat_whose_pasted_brief_it_may_have_cut() {
    let world = World::with_a_pasted_brief("ucnotes");
    let notes = World::upgraded(world.upgrade());
    names_the_cut(&notes, SEAT);
}

// A, the bound, ruled for a delivery that has pasted nothing yet: it still waits for a busy seat.
// The lead's box holds a person's draft and the colead's pane is gone, which the lead is owed.
// Kills: a stop that waits out the 30 s such a delivery may take, or that touches the draft.
#[test]
fn a_stop_names_the_busy_seat_whose_notice_it_may_have_cut() {
    let world = World::new("ucbusy");
    world
        .rig
        .tmux(&["send-keys", "-t", &world.main, "-l", DRAFT]);
    world.until("the draft", || world.composer(&world.main) == DRAFT);
    world.rig.tmux(&["kill-pane", "-t", &world.peer]);
    world.watch();
    // A delivery stores its text before it looks at the box.
    world.until("the notice that waits for the lead", || {
        fs::read_dir(world.dir().join("messages"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains("dead-notice"))
    });
    let since = Instant::now();
    let stop = Ended::of(world.start(None, None, &STOP));
    let took = since.elapsed();
    names_the_cut(&stop.said(), LEAD);
    stop.went_through();
    assert_eq!(world.watchdog(), None, "the watchdog outlived its stop");
    assert!(took < BOUNDED, "the stop took {took:?}");
    assert_eq!(world.composer(&world.main), DRAFT, "the draft was touched");
    assert!(!world.rig.receipt(A, LEAD).exists(), "Enter on a draft");
}

// A. A stop must work without its wait. Kills: a stop that ends with the lock's error, so that an
// upgrade leaves the old watchdog on the old core.
#[test]
fn a_stop_that_cannot_use_its_lock_says_so_and_goes_on() {
    let world = World::new("uclock");
    for name in LOCKS {
        world.watch_a_cycle();
        let lock = world.dir().join(name);
        let _ = fs::remove_file(&lock);
        fs::create_dir(&lock).expect("SETUP: a lock that cannot be used");
        let stop = Ended::of(world.start(None, None, &STOP));
        stop.went_through();
        assert_eq!(world.watchdog(), None, "the watchdog outlived its stop");
        let said = [stop.out.as_str(), stop.err.as_str()].concat();
        let warnings = said.lines().filter(|line| *line != STOPPED).count();
        assert_eq!(warnings, 1, "one warning about {name}: {said}");
        fs::remove_dir(&lock).expect("SETUP: a lock that can be used again");
    }
}

// A. The first stop hangs at its kill and keeps new deliveries out. Kills: a second stop that gives
// up at its bound instead of going on.
#[test]
fn a_second_stop_goes_on_while_the_first_hangs_at_its_kill() {
    let world = World::new("uctwo");
    world.watch_a_cycle();
    let shim = Shim::new(&world.rig, "run");
    shim.hold("kill-pane");
    let first = world.start(Some(&shim), None, &STOP);
    world.until("the first stop at its kill", || shim.reached("kill-pane"));
    let since = Instant::now();
    let second = Ended::of(world.start(None, None, &STOP));
    let took = since.elapsed();
    second.went_through();
    assert_eq!(world.watchdog(), None, "the watchdog outlived its stop");
    assert!(took < BOUNDED, "the second stop took {took:?}");
    shim.let_go("kill-pane");
    Ended::of(first);
}

// B. The stop stands at its kill while the watchdog goes on and a brief comes due. Kills: a wait
// that ends before the kill without keeping new deliveries out.
#[test]
fn no_delivery_starts_while_the_stop_is_at_its_kill() {
    let world = World::new("uckill");
    world.watch_a_cycle();
    let shim = Shim::new(&world.rig, "run");
    shim.hold("kill-pane");
    let stop = world.start(Some(&shim), None, &STOP);
    world.until("the stop at its kill", || shim.reached("kill-pane"));

    let due = world.brief(SHORT);
    let untouched = || fs::read_to_string(world.record()).is_ok_and(|now| now == due);
    world.three_cycles(|| !untouched());
    let quiet = untouched() && world.sent(SEAT, SHORT).is_empty();
    assert!(
        quiet && world.composer(&world.peer).is_empty(),
        "a delivery started before the kill: {}",
        world.facts(SESSION)
    );
    shim.let_go("kill-pane");
    Ended::of(stop).went_through();
    assert!(untouched(), "a delivery started: {}", world.facts(SESSION));

    // The brief really was due: the next watchdog delivers it.
    world.watch();
    world.until("the due brief", || world.sent(SEAT, SHORT).len() == 1);
}

// B. The kill fails, so the watchdog lives on, and the lead is owed a notice that came due in
// between. Such a notice gets three tries, and the stop ends long before the third. Kills: a
// delivery refused for the stop and booked as one that may have arrived.
#[test]
fn what_came_due_during_a_stop_that_failed_is_sent_later() {
    let world = World::new("ucfailed");
    world.watch_every("3", None);
    world.until("a first cycle", || world.beat().is_some());
    let shim = Shim::new(&world.rig, "run");
    shim.hold("kill-pane");
    shim.refuse("kill-pane");
    let stop = world.start(Some(&shim), None, &STOP);
    world.until("the stop at its kill", || shim.reached("kill-pane"));

    world.rig.tmux(&["kill-pane", "-t", &world.peer]);
    // The watchdog journals this alert just before its first try. The next cycle ends that try.
    world.until("the alert about the colead", || {
        world.events(SESSION).contains("\"action\":\"alert\"")
    });
    let tried = world.beat();
    world.until("the next cycle", || world.beat() != tried);
    shim.let_go("kill-pane");
    let stop = Ended::of(stop);
    assert_ne!(stop.code, Some(0), "SETUP: a failed stop: {}", stop.said());
    assert!(world.watchdog().is_some(), "SETUP: a live watchdog");
    world.until("the notice that came due", || {
        !world.sent(LEAD, DEAD).is_empty()
    });
    assert_eq!(world.sent(LEAD, DEAD).len(), 1);
}

// B. The orchestrator's watchdog has pasted the words after a move, and the client ignored the
// Enter. A later cycle may press it once more, but meets a stop at its kill. That kill fails, so
// the watchdog lives on. Kills: an Enter refused for the stop and booked as one that may have
// arrived, which leaves the text in the box for good.
#[test]
fn words_left_in_the_box_are_sent_after_a_stop_that_failed() {
    let world = World::new("ucwait");
    let meta = world.dir().join("meta");
    let rows = fs::read_to_string(&meta).expect("SETUP: the meta");
    let launch = format!("launch_id.main={B}");
    let rows = edit_once(&rows, "launch_id.main=tok-main", &launch);
    let owed = format!("meta_agent=true\nsweep_sec=0\nreseat_continuation.main=owed:kept:{B}\n");
    fs::write(&meta, rows + &owed).expect("SETUP: an orchestrator after its move");
    fs::write(world.mark(LEAD, "deaf"), "").expect("SETUP: a client that ignores Enter");
    let own = Shim::new(&world.rig, "own");
    own.hold("paste-buffer");
    world.watch_every("3", Some(&own));
    world.until("the watchdog's own paste", || own.reached("paste-buffer"));

    // The stop comes while the paste is open, so no cycle can press Enter before the stop is there.
    let shim = Shim::new(&world.rig, "run");
    shim.hold("kill-pane");
    shim.refuse("kill-pane");
    let mut stop = world.start(Some(&shim), None, &STOP);
    world.until_it_waits(&shim, &mut stop);
    own.let_go("paste-buffer");
    world.until("the words to be booked", || {
        world
            .events(SESSION)
            .contains("\"action\":\"auto-reseat-notice\"")
    });
    let rows = fs::read_to_string(&meta).expect("SETUP: the meta");
    assert!(
        rows.contains("\nreseat_continuation.main=claimed:")
            && !world.composer(&world.main).is_empty(),
        "SETUP: words left in the box: {}",
        world.facts(SESSION)
    );
    let mut cycle = world.beat();
    fs::remove_file(world.mark(LEAD, "deaf")).expect("SETUP: a client that takes Enter again");
    world.until("the stop at its kill", || shim.reached("kill-pane"));
    // The first of these cycles wants to press Enter, and the second begins after it.
    for _ in 0..2 {
        world.until("the next cycle", || world.beat() != cycle);
        cycle = world.beat();
    }
    shim.let_go("kill-pane");
    let stop = Ended::of(stop);
    assert_ne!(stop.code, Some(0), "SETUP: a failed stop: {}", stop.said());
    assert!(world.watchdog().is_some(), "SETUP: a live watchdog");
    world.three_cycles(|| !world.sent(LEAD, CONTINUATION).is_empty());
    assert_eq!(
        world.sent(LEAD, CONTINUATION).len(),
        1,
        "the words were not sent once: {}",
        world.facts(SESSION)
    );
}

// The hint only names a seat in a warning. Kills: a watchdog that delivers nothing without it.
#[test]
fn a_watchdog_that_cannot_note_its_seat_still_delivers() {
    let world = World::new("uchint");
    fs::create_dir(world.dir().join(HINT)).expect("SETUP: a hint that cannot be written");
    world.brief(SHORT);
    world.watch();
    world.until("the due brief", || world.sent(SEAT, SHORT).len() == 1);
}

// A, not slower. The delivery in progress belongs to another sender, and this watchdog has none.
// Kills: a stop that waits for whoever holds the seat's own send lock, and a fixed grace.
#[test]
fn a_stop_does_not_pause_for_the_delivery_of_another_sender() {
    let world = World::new("ucother");
    world.watch_a_cycle();
    world.hold(SEAT);
    let body = long();
    let send = ["@s", "send", SEAT, body.as_str()];
    let other = world.start(None, Some(&world.main), &send);
    world.until_pasted(SEAT);

    let shim = Shim::new(&world.rig, "run");
    let stop = Ended::of(world.start(Some(&shim), None, &STOP));
    stop.went_through();
    assert!(!stop.said().contains(CUT), "no cut: {}", stop.said());
    let pause = shim.longest_pause();
    assert!(pause < PAUSE, "the stop paused for {pause} s");

    world.release(SEAT);
    let other = Ended::of(other);
    assert_eq!(other.code, Some(0), "the other sender: {}", other.said());
    assert_eq!(world.sent(SEAT, "LONG BODY").len(), 1);
}

// C. A person types beside the pasted text while the stop waits. The box then holds text that no
// watchdog can prove to be its own. Kills: a stop, or a new watchdog, that finishes a left text
// with a bare Enter.
#[test]
fn nobody_presses_enter_on_words_a_person_typed_beside_the_paste() {
    let world = World::with_a_pasted_brief("ucwords");
    fs::write(world.mark(SEAT, "beside"), BESIDE).expect("SETUP: a person's words");
    let stop = world.while_it_waits(&STOP, || world.release(SEAT));
    stop.went_through();
    let left = world.composer(&world.peer);
    assert!(
        left.contains(POINTER) && left.ends_with(BESIDE),
        "the paste and the person's words stay: {left:?}"
    );

    // A new watchdog has a brief for this very box, so it looks at it.
    world.brief(SHORT);
    world.watch();
    let entered = || world.rig.receipt(A, SEAT).exists();
    world.three_cycles(entered);
    assert!(!entered(), "Enter on a person's words: {left:?}");
    assert_eq!(world.composer(&world.peer), left, "the box was touched");
}
