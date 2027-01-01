//! Drive a watchdog started with `_watchdog-run --step-channel <channel>` one
//! verdict cycle at a time.
//!
//! The daemon runs its startup cycle on its own, signals `<channel>-done`, and
//! then waits for a signal on `<channel>`. Each further cycle needs one signal
//! and acknowledges itself with one done. A signal that finds no waiter is kept
//! for the next waiter, but a second one before that waiter comes CANCELS it
//! (tmux 3.7b: the signal of a channel that is already woken removes the
//! channel), and the daemon ignores a failed done signal. So a done can be lost
//! without any cycle failing. [`Stepper::step_until_within`] therefore never
//! trusts the done alone: when the caller's proof holds and the done is overdue
//! it goes on, and when a wait ends without its proof it says what the fixture
//! left behind ([`Stepper::stall_report`]). Every wait client this helper starts
//! ends by a signal on its own channel and is then reaped: a killed `wait-for`
//! client keeps a server descriptor until its channel's next signal.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::OwnedChild;
use super::phase2::run_tmux;

/// How long one cycle may take to acknowledge itself. A stepped cycle can
/// still hold the send helper's 30-second defer twice.
const DONE_BOUND: Duration = Duration::from_secs(90);

/// How long [`Stepper::step_until`] keeps stepping, in real time.
const UNTIL_BOUND: Duration = Duration::from_secs(90);

/// How long a released wait client gets to exit before it is killed: only a
/// server that stopped answering takes that long.
const RELEASE_BOUND: Duration = Duration::from_secs(5);

/// How often a pending wait client is looked at.
const POLL: Duration = Duration::from_millis(10);

/// The least a step's done may stay overdue after the caller's proof holds
/// before the wait goes on without it. The proof is usually written inside the
/// cycle, and a cycle can run on for a defer of 30 seconds, so a done that is
/// only late must still be waited for ([`Stepper::done_grace`] raises this to
/// three times the slowest cycle seen).
const DONE_GRACE: Duration = Duration::from_secs(30);

/// How often a wait looks at the caller's proof.
const PROOF_POLL: Duration = Duration::from_millis(250);

/// The fixture records a stall report reads, relative to the socket's folder.
const RECORDS: [&str; 8] = [
    "watch.err",
    "watch.out",
    "step-err",
    "attempts",
    "actions",
    "notifications",
    "decline-proofs",
    "published-cycles",
];

/// The lines and bytes of one record a stall report shows.
const REPORT_LINES: usize = 12;
const REPORT_LINE_BYTES: usize = 300;

/// How a wait for one done ended.
enum Waited {
    /// The done came after this long.
    Done(Duration),
    /// The caller's proof held while the done stayed overdue past its grace.
    Proof,
    /// The caller's deadline passed with neither.
    Late,
}

/// One stepped daemon's two channels on one tmux server.
pub(super) struct Stepper {
    socket: PathBuf,
    channel: String,
    done: String,
    bound: Duration,
    cycles: u64,
    /// The least done grace, [`DONE_GRACE`] unless a test set it.
    grace: Duration,
    /// The longest a done took so far, startup cycle included.
    slowest: Duration,
    /// Set once [`Stepper::step_until_within`] went on without a step's done:
    /// the next call first waits for that done, so a late one is counted and
    /// never mistaken for the done of the step after it.
    owed: bool,
    /// Set once [`Stepper::step_until_within`] gave up with a step in flight:
    /// that step's done may still come, so no later count would be exact.
    lost: bool,
}

impl Stepper {
    /// A stepper for the daemon on `socket` that steps on `channel`.
    pub(super) fn new(socket: &Path, channel: &str) -> Self {
        Self::with_timeout(socket, channel, DONE_BOUND)
    }

    /// [`Stepper::new`] whose every done wait gives up after `bound`.
    pub(super) fn with_timeout(socket: &Path, channel: &str, bound: Duration) -> Self {
        Self {
            socket: socket.to_owned(),
            channel: channel.to_owned(),
            done: format!("{channel}-done"),
            bound,
            cycles: 0,
            grace: DONE_GRACE,
            slowest: Duration::ZERO,
            owed: false,
            lost: false,
        }
    }

    /// [`Stepper::with_timeout`] whose overdue done is given `grace` (not
    /// [`DONE_GRACE`]) once the caller's proof holds.
    pub(super) fn with_done_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// Consume the startup cycle's done. It is the origin: [`Stepper::cycles`]
    /// stays zero.
    pub(super) fn ready(&mut self) {
        self.still_counting();
        self.settle_owed(None);
        if let Waited::Done(took) = self.await_done(None, None) {
            self.slowest = self.slowest.max(took);
        }
    }

    /// Run exactly one more verdict cycle and return once it has completed.
    pub(super) fn step(&mut self) {
        self.still_counting();
        self.settle_owed(None);
        self.signal(&self.channel);
        if let Waited::Done(took) = self.await_done(None, None) {
            self.slowest = self.slowest.max(took);
        }
        self.cycles += 1;
    }

    /// Run exactly `n` more verdict cycles, one after another.
    pub(super) fn steps(&mut self, n: u64) {
        for _ in 0..n {
            self.step();
        }
    }

    /// Check `ready`, and step while it is false. Returns the cycles this call
    /// used, or `None` once [`UNTIL_BOUND`] of real time has passed, so the
    /// caller fails with its own diagnostics.
    pub(super) fn step_until(&mut self, ready: impl Fn() -> bool) -> Option<u64> {
        self.step_until_within(UNTIL_BOUND, ready)
    }

    /// [`Stepper::step_until`] with its own real-time `bound`. The bound holds
    /// inside a step too: a done still missing when it passes is released and
    /// reaped, and the call returns `None`.
    ///
    /// A done is not the only proof a cycle ran. While one is overdue and
    /// `ready` holds for [`Stepper::done_grace`], the call returns the cycles
    /// used, the step in flight counted: the proof is the thing the caller
    /// asked for, and a lost done must not hide it. A done that never comes
    /// and no proof still end at the bound, and every `None` first writes
    /// [`Stepper::stall_report`] to stderr.
    pub(super) fn step_until_within(
        &mut self,
        bound: Duration,
        ready: impl Fn() -> bool,
    ) -> Option<u64> {
        self.still_counting();
        let deadline = Instant::now() + bound;
        if !self.settle_owed(Some(deadline)) {
            return self.give_up("the done of an earlier step is still missing");
        }
        let mut used = 0;
        loop {
            if ready() {
                return Some(used);
            }
            if Instant::now() >= deadline {
                return self.give_up("the proof did not hold in time");
            }
            self.signal(&self.channel);
            match self.await_done(Some(deadline), Some(&ready)) {
                Waited::Done(took) => {
                    self.slowest = self.slowest.max(took);
                    self.cycles += 1;
                    used += 1;
                }
                Waited::Proof => {
                    self.owed = true;
                    let note = self.stall_report("the done is overdue, the proof holds: going on");
                    Self::say(&note);
                    return Some(used + 1);
                }
                Waited::Late => {
                    self.lost = true;
                    return self.give_up("a step's done is still missing");
                }
            }
        }
    }

    /// The cycles stepped since [`Stepper::ready`].
    pub(super) const fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Refuse to go on after [`Stepper::step_until_within`] gave up with a
    /// step in flight, before any signal or predicate.
    fn still_counting(&self) {
        assert!(
            !self.lost,
            "watchdog step: {} gave up with a step in flight after {} completed cycles; \
             it cannot count further",
            self.channel, self.cycles
        );
    }

    /// How long a done may stay overdue once the proof holds: the least grace,
    /// or three times the slowest done seen when that is more, so a loaded host
    /// whose cycles are slow is waited for as it always was.
    fn done_grace(&self) -> Duration {
        self.grace.max(self.slowest.saturating_mul(3))
    }

    /// Wait for the done [`Stepper::step_until_within`] went on without, if one
    /// is owed. `false` when `until` passed first.
    fn settle_owed(&mut self, until: Option<Instant>) -> bool {
        if !self.owed {
            return true;
        }
        match self.await_done(until, None) {
            Waited::Done(took) => {
                self.slowest = self.slowest.max(took);
                self.cycles += 1;
                self.owed = false;
                true
            }
            Waited::Proof | Waited::Late => false,
        }
    }

    /// Say why a wait ended without its proof, and end it.
    fn give_up(&self, why: &str) -> Option<u64> {
        Self::say(&self.stall_report(why));
        None
    }

    /// Write `text` to stderr, where a failing test's output shows it.
    fn say(text: &str) {
        let _ = writeln!(std::io::stderr(), "{text}");
    }

    /// What a stalled wait leaves to read: the cycles and the slowest done so
    /// far, the `ae` processes this test still has (the daemon is one), and the
    /// tail of each record the fixture keeps beside the socket and of each
    /// session journal. It is for the failure message of the test that called
    /// the wait, so a recurrence names its cause.
    #[allow(
        clippy::disallowed_methods,
        reason = "a failure report reads only the private fixture beside its socket"
    )]
    pub(super) fn stall_report(&self, why: &str) -> String {
        let mut out = format!(
            "watchdog step: {why}: channel {} after {} completed cycles, slowest done {:?}, \
             done grace {:?}, step owed {}\n",
            self.channel,
            self.cycles,
            self.slowest,
            self.done_grace(),
            self.owed
        );
        let me = std::process::id();
        let _ = match ae::procs::snapshot() {
            None => writeln!(out, "  daemon: the process table could not be read"),
            Some(rows) => {
                let alive: Vec<u32> = rows
                    .iter()
                    .filter(|row| row.ppid == me)
                    .filter(|row| {
                        Path::new(&row.comm)
                            .file_name()
                            .is_some_and(|name| name == "ae")
                    })
                    .map(|row| row.pid)
                    .collect();
                if alive.is_empty() {
                    writeln!(
                        out,
                        "  daemon: no ae child process of this test (it has ended)"
                    )
                } else {
                    writeln!(out, "  daemon: ae child processes of this test: {alive:?}")
                }
            }
        };
        let root = self.socket.parent().unwrap_or_else(|| Path::new("."));
        let mut records: Vec<PathBuf> = RECORDS.iter().map(|name| root.join(name)).collect();
        if let Ok(sessions) = std::fs::read_dir(root.join("sessions")) {
            let mut journals: Vec<PathBuf> = sessions
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("events.jsonl"))
                .collect();
            journals.sort();
            records.extend(journals);
        }
        for record in records {
            let Ok(body) = std::fs::read_to_string(&record) else {
                continue;
            };
            let age = std::fs::metadata(&record)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| at.elapsed().ok());
            let _ = writeln!(
                out,
                "  {} ({} lines, last written {age:?} ago):",
                record.strip_prefix(root).unwrap_or(&record).display(),
                body.lines().count()
            );
            let lines: Vec<&str> = body.lines().collect();
            for line in lines.iter().skip(lines.len().saturating_sub(REPORT_LINES)) {
                let cut: String = line.chars().take(REPORT_LINE_BYTES).collect();
                let _ = writeln!(out, "    {cut}");
            }
        }
        out
    }

    /// Wait for one done, until this stepper's own bound or `until`, whichever
    /// comes first. Either way the wait client is released and reaped first.
    /// With a `proof`, the wait also ends once it has held for
    /// [`Stepper::done_grace`] ([`Waited::Proof`]), and a last look at it at
    /// `until` still counts. Past `until` otherwise the answer is
    /// [`Waited::Late`]; past the own bound the wait fails, naming the
    /// channel and the cycles completed.
    fn await_done(&self, until: Option<Instant>, proof: Option<&dyn Fn() -> bool>) -> Waited {
        let mut waiter = super::cli::tmux_waiter(&self.socket, &self.done)
            .unwrap_or_else(|why| panic!("watchdog step: no wait client on {}: {why}", self.done));
        let began = Instant::now();
        let own = began + self.bound;
        let deadline = until.map_or(own, |until| until.min(own));
        let grace = self.done_grace();
        let (mut looked, mut held) = (began, None::<Instant>);
        loop {
            match waiter.try_wait() {
                Ok(Some(status)) => {
                    assert!(
                        status.success(),
                        "watchdog step: the wait on {} ended without a signal ({status}) after {} completed cycles",
                        self.done,
                        self.cycles
                    );
                    return Waited::Done(began.elapsed());
                }
                Ok(None) if Instant::now() < deadline => {}
                Ok(None) | Err(_) => break,
            }
            if let Some(holds) = proof {
                let now = Instant::now();
                if now.duration_since(looked) >= PROOF_POLL {
                    looked = now;
                    held = if holds() { held.or(Some(now)) } else { None };
                }
                if held.is_some_and(|at| now.duration_since(at) >= grace) {
                    self.release(&self.done, &mut waiter);
                    return Waited::Proof;
                }
            }
            std::thread::sleep(POLL);
        }
        self.release(&self.done, &mut waiter);
        if until.is_some_and(|until| until < own) {
            return if proof.is_some_and(|holds| holds()) {
                Waited::Proof
            } else {
                Waited::Late
            };
        }
        panic!(
            "watchdog step: {} not signalled within {:?} after {} completed cycles",
            self.done, self.bound, self.cycles
        );
    }

    /// End `waiter` the way it is meant to end, with a signal on its own
    /// channel, and reap it. Past [`RELEASE_BOUND`] the drop kills it.
    fn release(&self, channel: &str, waiter: &mut OwnedChild) {
        self.signal(channel);
        let deadline = Instant::now() + RELEASE_BOUND;
        while matches!(waiter.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
    }

    /// Signal `channel` on this stepper's server.
    fn signal(&self, channel: &str) {
        assert!(
            signal(&self.socket, channel),
            "watchdog step: signal {channel} on {}",
            self.socket.display()
        );
    }
}

impl Drop for Stepper {
    /// One signal on the step channel, so a step wait a killed daemon left
    /// behind is released rather than left holding a server descriptor.
    fn drop(&mut self) {
        let _ = signal(&self.socket, &self.channel);
    }
}

/// Signal `channel` once on the tmux server at `socket`.
fn signal(socket: &Path, channel: &str) -> bool {
    let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
        ae::meta::Selector::Socket(socket.to_owned()),
    ));
    args.extend(["wait-for", "-S", "--", channel].map(str::to_owned));
    run_tmux(&args, socket.parent().unwrap_or_else(|| Path::new("."))).0
}

/// The helper's own regressions, on a real private tmux server.
mod regressions {
    #![allow(
        clippy::disallowed_methods,
        clippy::expect_used,
        reason = "the regressions read and write only their own scratch fixture"
    )]

    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::super::cli::OwnedChild;
    use super::{POLL, Stepper, signal};

    /// Start a quota-off stepped daemon for `rig` on `channel`, its quota trace in
    /// `step-trace`: one `skipped` line per iteration.
    fn stepped_daemon(rig: &super::super::seat_relaunch::Rig, channel: &str) -> OwnedChild {
        daemon(rig, &["--step-channel", channel])
    }

    /// Start a quota-off daemon for `rig` at `--interval 1`, with `step` added
    /// to its flags, its quota trace in `step-trace`.
    fn daemon(rig: &super::super::seat_relaunch::Rig, step: &[&str]) -> OwnedChild {
        let config = rig.scratch.join("config");
        let text = std::fs::read_to_string(&config).expect("fixture config");
        std::fs::write(&config, format!("{text}quota = off\n")).expect("quota off, receipts kept");
        std::fs::write(rig.scratch.join("step-trace"), "").expect("fresh receipt file");
        let mut runner = super::super::cli::ae();
        let bin = rig.scratch.join("record");
        if bin.is_dir() {
            let path = super::super::cli::shadowed_path();
            runner.env("PATH", format!("{}:{path}", bin.display()));
        }
        runner
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&rig.dir)
            .args(["--interval", "1"])
            .args(step)
            .args([
                "--quota-every-secs",
                "1",
                "--idle-nudge-secs",
                "0",
                "--tg-supervise-secs",
                "0",
            ])
            .env("HOME", &rig.scratch)
            .env("AE_HOME", &rig.scratch)
            .env("CONFIG_FILE", &config)
            .env("AE_TEST_QUOTA_TRACE", rig.scratch.join("step-trace"))
            .env_remove("AE_NO_AUTOSTART")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(rig.scratch.join("step-err")).expect("daemon log"))
            .spawn()
            .expect("real stepped watchdog")
    }

    fn card_session(tag: &str, switch: &str) -> super::super::seat_relaunch::Rig {
        use std::os::unix::fs::PermissionsExt as _;
        let rig = super::super::seat_relaunch::Rig::new(tag);
        // Count launches even if the child reads the switch and immediately exits.
        let bin = rig.scratch.join("record");
        std::fs::create_dir(&bin).expect("private PATH entry");
        let shim = bin.join("nohup");
        std::fs::write(
            &shim,
            r#"#!/bin/sh
if [ "$2" = "_cards-publish" ]; then
  printf '%s\n' "$#" "$@" >> "$AE_HOME/launches"
fi
exec /usr/bin/nohup "$@"
"#,
        )
        .expect("record the turn");
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o700)).expect("recorder");
        std::fs::write(rig.scratch.join("launches"), "").expect("empty launch log");
        let gh = rig.scratch.join("gh");
        // The private PATCH waits for our release. Even after an assertion failure the
        // removal of the fixture or the finite loop frees the detached writer.
        std::fs::write(&gh, r#"#!/bin/sh
d="${0%/*}"
printf '%s\n' "$5" >> "$d/calls"
case "$5:$6" in
GET:repos/owner/cards) printf '{"full_name":"owner/cards","private":true}' ;;
GET:repos/owner/cards/issues/12) printf '{"number":12,"url":"https://api.github.com/repos/owner/cards/issues/12","body":null}' ;;
PATCH:repos/owner/cards/issues/12)
  body=$(/bin/cat "$8") || exit 91
  : > "$d/blocked"
  i=0
  while [ ! -e "$d/go" ] && [ -d "$d" ] && [ "$i" -lt 140 ]; do
    /bin/sleep 0.1
    i=$((i + 1))
  done
  [ -e "$d/go" ] || exit 92
  printf '{"number":12,"url":"https://api.github.com/repos/owner/cards/issues/12",%s' "${body#?}" ;;
*) exit 93 ;;
esac
"#).expect("the private gh");
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).expect("executable");
        let file = rig.scratch.join("config");
        let original = std::fs::read_to_string(&file).expect("the session config");
        std::fs::write(
            file,
            format!(
                "[cards]\nname = alpha\nrepo = owner/cards\n\
            instances = alpha:12\nawake = 08:00-20:00\ngh = {}\n[features]\ncards = {switch}\n{original}",
                gh.display()
            ),
        )
        .expect("cards config");
        rig
    }

    /// The same live session stops publishing when its watchdog goes away.
    #[test]
    fn cards_alone_doctor_distinguishes_a_watchdog_from_its_session() {
        let rig = card_session("cardwho", "on");
        let pane = rig.new_pane("observer", "_watchdog");
        let pid = rig.pane_fact(&pane, "#{pane_pid}");
        let file = rig.dir.join(".watchdog.pid");
        std::fs::write(&file, pid).expect("register the live pane");
        let check = |expected: &str| {
            let (_, out, err) = rig.run_top(&rig.main_pane, &["doctor"]);
            assert!(
                out.lines()
                    .any(|line| line.contains(" cards ") && line.contains(expected)),
                "{out}{err}"
            );
        };
        check("no running bridge found: a session watchdog publishes, alerts wait for a bridge");
        assert!(rig.tmux(&["kill-pane", "-t", &pane]).0);
        std::fs::remove_file(file).expect("remove the registration");
        assert!(rig.tmux(&["has-session", "-t", &rig.session]).0);
        check("no running publisher found: start a session watchdog or a bridge");
        assert!(!rig.scratch.join("calls").exists());
    }

    fn launches(home: &std::path::Path) -> String {
        std::fs::read_to_string(home.join("launches")).expect("publisher argv")
    }

    fn stop_card_session(
        rig: &super::super::seat_relaunch::Rig,
        channel: &str,
        child: &mut OwnedChild,
    ) {
        std::fs::remove_file(rig.dir.join("meta")).expect("ordinary stop");
        assert!(signal(&rig.sock, channel));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().expect("watchdog status") {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < deadline, "watchdog joined the writer");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn cards_alone_a_blocked_publish_outlives_the_watchdog_and_its_next_duty() {
        let rig = card_session("cardturn", "on");
        let home = &rig.scratch;
        let channel = "cards-first";
        let mut child = stepped_daemon(&rig, channel);
        let mut steps = Stepper::with_timeout(&rig.sock, channel, Duration::from_secs(5));
        steps.ready();
        let held = || {
            ae::store::lock(&home.join("cards/lock"), Duration::ZERO)
                .err()
                .map(|error| error.kind())
        };
        let until = Instant::now() + Duration::from_secs(10);
        while launches(home).is_empty() {
            assert!(
                Instant::now() < until,
                "no publisher launch, log {:?}",
                std::fs::read_to_string(home.join("step-err"))
            );
            std::thread::sleep(POLL);
        }
        while !home.join("blocked").exists() {
            assert!(
                Instant::now() < until,
                "no PATCH, calls {:?}, log {:?}",
                std::fs::read_to_string(home.join("calls")),
                std::fs::read_to_string(home.join("step-err"))
            );
            std::thread::sleep(POLL);
        }
        steps.step();
        assert_eq!(
            std::fs::read_to_string(home.join("step-trace")).expect("duties"),
            "skipped\nskipped\n"
        );
        stop_card_session(&rig, channel, &mut child);
        let core = std::fs::canonicalize(env!("CARGO_BIN_EXE_ae")).expect("this core");
        assert_eq!(
            launches(home),
            format!("2\n{}\n_cards-publish\n", core.display())
        );
        assert_eq!(
            held(),
            Some(std::io::ErrorKind::WouldBlock),
            "the exchange lost its owner or the bounded PATCH fixture expired"
        );
        std::fs::write(home.join("go"), "").expect("release PATCH");
        super::super::support::evidence("the surviving writer confirms its own issue", || {
            let state =
                std::fs::read_to_string(home.join("cards/state")).map_err(|why| why.to_string())?;
            if state.contains(" 12\ncard v1\nname: alpha\n") && held().is_none() {
                Ok(())
            } else {
                Err(state)
            }
        });
        let receipt = super::super::cli::ae()
            .env("AE_HOME", home)
            .env("HOME", home)
            .env_remove("AE_NO_AUTOSTART")
            .arg("_cards-publish")
            .output()
            .expect("another publisher");
        assert!(receipt.status.success(), "{receipt:?}");
        assert_eq!(
            std::fs::read_to_string(home.join("calls")).expect("one turn"),
            "GET\nGET\nPATCH\n"
        );
    }

    #[test]
    fn cards_alone_the_child_rechecks_the_autostart_veto() {
        let rig = card_session("cardveto", "on");
        let answer = super::super::cli::ae()
            .env("AE_HOME", &rig.scratch)
            .env("HOME", &rig.scratch)
            .env("AE_NO_AUTOSTART", "1")
            .arg("_cards-publish")
            .output()
            .expect("the hidden writer");
        assert!(answer.status.success(), "{answer:?}");
        assert!(!rig.scratch.join("calls").exists() && !rig.scratch.join("cards").exists());
    }

    #[test]
    fn cards_alone_off_creates_neither_a_turn_nor_a_lock() {
        let rig = card_session("cardoff", "off");
        let channel = "cards-off";
        let mut child = stepped_daemon(&rig, channel);
        let mut steps = Stepper::new(&rig.sock, channel);
        steps.ready();
        steps.steps(2);
        stop_card_session(&rig, channel, &mut child);
        assert_eq!(launches(&rig.scratch), "");
        assert!(!rig.scratch.join("calls").exists() && !rig.scratch.join("cards").exists());
    }

    #[test]
    fn a_leading_dash_channel_steps_a_real_daemon_exactly() {
        // `-` may lead a channel name the grammar accepts; tmux must read it as
        // the channel, not as a flag, on every wait and every signal.
        let rig = super::super::seat_relaunch::Rig::new("stepdash");
        let channel = "-stepdash";
        let mut daemon = stepped_daemon(&rig, channel);
        let mut stepper = Stepper::with_timeout(&rig.sock, channel, Duration::from_secs(20));
        stepper.ready();
        stepper.steps(2);
        assert_eq!(stepper.cycles(), 2);
        let trace = std::fs::read_to_string(rig.scratch.join("step-trace")).expect("receipts");
        assert_eq!(
            trace,
            "skipped\n".repeat(3),
            "the startup cycle and two steps, nothing more"
        );
        std::fs::remove_file(rig.dir.join("meta")).expect("request the ordinary stop");
        assert!(signal(&rig.sock, channel), "signal {channel}");
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = daemon.try_wait().expect("read daemon exit") {
                break status;
            }
            assert!(Instant::now() < deadline, "the stepped daemon did not stop");
            std::thread::sleep(POLL);
        };
        assert!(status.success(), "{status}");
    }

    #[test]
    fn step_until_returns_none_at_its_overall_bound_while_a_done_is_late() {
        // No daemon: the only done is one this test sends after the overall bound.
        let rig = super::super::seat_relaunch::Rig::new("stepbound");
        let late = {
            let socket = rig.sock.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                signal(&socket, "stepbound-done")
            })
        };
        let mut stepper = Stepper::with_timeout(&rig.sock, "stepbound", Duration::from_secs(30));
        let start = Instant::now();
        let got = stepper.step_until_within(Duration::from_secs(1), || false);
        let took = start.elapsed();
        assert_eq!(got, None);
        assert!(
            took >= Duration::from_secs(1) && took < Duration::from_secs(3),
            "returned at its own bound, before the late done: {took:?}"
        );
        assert_eq!(
            stepper.cycles(),
            0,
            "the late cycle never completed inside the bound"
        );
        assert!(
            late.join().expect("late signaller"),
            "the late done was sent"
        );
    }

    /// Raise `flag` after `after`: the proof a cycle leaves behind.
    fn raise_after(flag: &Arc<AtomicBool>, after: Duration) -> std::thread::JoinHandle<()> {
        let flag = Arc::clone(flag);
        std::thread::spawn(move || {
            std::thread::sleep(after);
            flag.store(true, Ordering::SeqCst);
        })
    }

    #[test]
    fn step_until_ends_on_its_evidence_when_the_done_is_lost() {
        // No daemon: the cycle's proof is a flag and its done never comes, as when
        // the daemon's one `wait-for -S` failed or tmux dropped a doubled signal.
        let rig = super::super::seat_relaunch::Rig::new("steplost");
        let flag = Arc::new(AtomicBool::new(false));
        let raiser = raise_after(&flag, Duration::from_millis(200));
        let mut stepper = Stepper::with_timeout(&rig.sock, "steplost", Duration::from_secs(30))
            .with_done_grace(Duration::from_millis(600));
        let start = Instant::now();
        let got = stepper.step_until_within(Duration::from_secs(5), || flag.load(Ordering::SeqCst));
        let took = start.elapsed();
        raiser.join().expect("proof raiser");
        assert_eq!(got, Some(1), "the step in flight is the one that was used");
        assert!(
            took >= Duration::from_millis(600) && took < Duration::from_secs(4),
            "the overdue done got its grace and the wait then ended on the proof: {took:?}"
        );
        assert!(stepper.owed, "the step in flight is owed its done");
    }

    #[test]
    fn a_lost_done_without_evidence_still_fails_at_the_bound_and_says_where_to_look() {
        let rig = super::super::seat_relaunch::Rig::new("stepmiss");
        std::fs::write(
            rig.scratch.join("watch.err"),
            "ae: watchdog: sentinel-from-the-daemon-log\n",
        )
        .expect("daemon log");
        let mut stepper = Stepper::with_timeout(&rig.sock, "stepmiss", Duration::from_secs(30))
            .with_done_grace(Duration::from_millis(200));
        let start = Instant::now();
        let got = stepper.step_until_within(Duration::from_secs(2), || false);
        let took = start.elapsed();
        assert_eq!(got, None, "no proof: the bound decides, never the grace");
        assert!(
            took >= Duration::from_secs(2) && took < Duration::from_secs(6),
            "{took:?}"
        );
        let report = stepper.stall_report("test");
        assert!(report.contains("sentinel-from-the-daemon-log"), "{report}");
        assert!(report.contains("daemon:"), "{report}");
    }

    #[test]
    fn a_done_that_follows_its_evidence_inside_the_grace_keeps_the_stepper_counting() {
        let rig = super::super::seat_relaunch::Rig::new("stepgrace");
        let flag = Arc::new(AtomicBool::new(false));
        let raiser = raise_after(&flag, Duration::from_millis(100));
        let late = {
            let socket = rig.sock.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(700));
                signal(&socket, "stepgrace-done")
            })
        };
        let mut stepper = Stepper::with_timeout(&rig.sock, "stepgrace", Duration::from_secs(30))
            .with_done_grace(Duration::from_secs(5));
        let got =
            stepper.step_until_within(Duration::from_secs(10), || flag.load(Ordering::SeqCst));
        assert_eq!(got, Some(1));
        assert!(
            !stepper.lost && !stepper.owed,
            "the done came: nothing was given up or owed"
        );
        assert_eq!(stepper.cycles(), 1);
        raiser.join().expect("proof raiser");
        assert!(late.join().expect("late signaller"), "the done was sent");
        let next = {
            let socket = rig.sock.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                signal(&socket, "stepgrace-done")
            })
        };
        stepper.step();
        assert_eq!(stepper.cycles(), 2, "the stepper still counts exactly");
        assert!(next.join().expect("second signaller"));
    }

    #[test]
    fn a_done_that_comes_after_the_wait_went_on_is_counted_before_the_next_step() {
        // The grace is spent (300 ms) and the wait goes on its proof. The done is
        // sent only after that, so it is late on any machine: the next call takes
        // it, so it is never read as the done of the step after.
        let rig = super::super::seat_relaunch::Rig::new("steplate");
        let mut stepper = Stepper::with_timeout(&rig.sock, "steplate", Duration::from_secs(30))
            .with_done_grace(Duration::from_millis(300));
        // The proof fails the first look and holds after it: one step is in flight.
        let looks = Cell::new(0);
        let proof = || looks.replace(looks.get() + 1) > 0;
        // Less than the 30 s grace a stepper has when a test sets none.
        let bound = Duration::from_secs(20);
        let start = Instant::now();
        let got = stepper.step_until_within(bound, proof);
        assert!(start.elapsed() < bound, "the grace ended the wait");
        assert_eq!(got, Some(1), "the step in flight counts");
        assert!(stepper.owed, "its done is still owed");
        let sent = Arc::new(AtomicBool::new(false));
        let late = {
            let (socket, sent) = (rig.sock.clone(), Arc::clone(&sent));
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                sent.store(true, Ordering::SeqCst);
                signal(&socket, "steplate-done")
            })
        };
        let again = stepper.step_until_within(bound, || true);
        assert!(sent.load(Ordering::SeqCst), "it waited");
        assert_eq!(again, Some(0), "the proof already holds");
        assert!(!stepper.owed);
        assert_eq!(stepper.cycles(), 1, "the late done was counted once");
        assert!(late.join().expect("late signaller"), "the done was sent");
    }

    #[test]
    fn an_unstepped_daemon_follows_a_server_rebind_and_publishes_on_the_new_server() {
        // The rebind refusal belongs to a stepped daemon alone: an unstepped one
        // adopts the server its record names and keeps watching its session
        // there.
        let rig = super::super::seat_relaunch::Rig::new("unsteprebind");
        let other = super::super::seat_relaunch::Rig::new("unstepother");
        // The same session name on the other private server, not yet watched.
        assert!(
            other.tmux(&["new-session", "-d", "-s", &rig.session]).0,
            "the session on the other server"
        );
        let target = format!("={}:", rig.session);
        let published_there = || {
            other
                .tmux(&[
                    "show-options",
                    "-qv",
                    "-t",
                    &target,
                    ae::tmux::WATCHDOG_STATUS_OPTION,
                ])
                .1
                .trim()
                .to_owned()
        };
        assert_eq!(published_there(), "", "nothing published there yet");
        let log = || std::fs::read_to_string(rig.scratch.join("step-err")).unwrap_or_default();
        let mut child = daemon(&rig, &[]);
        let trace = rig.scratch.join("step-trace");
        let deadline = Instant::now() + Duration::from_secs(20);
        while std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .count()
            == 0
        {
            assert!(
                Instant::now() < deadline,
                "no first cycle on the old server"
            );
            std::thread::sleep(POLL);
        }
        let meta = rig.dir.join("meta");
        let old = std::fs::read_to_string(&meta).expect("fixture meta");
        let rebound = old.replace(
            &format!("tmux_server={}\n", rig.sock.display()),
            &format!("tmux_server={}\n", other.sock.display()),
        );
        assert_ne!(rebound, old, "the server selector actually changed");
        std::fs::write(&meta, rebound).expect("rebind the fixture server");
        // A fresh publication on the new server, by a daemon still running.
        let deadline = Instant::now() + Duration::from_secs(20);
        while published_there().is_empty() {
            let exited = child.try_wait().expect("read daemon exit");
            assert!(
                exited.is_none(),
                "the daemon stopped instead of watching on the new server: {exited:?}\n{}",
                log()
            );
            assert!(
                Instant::now() < deadline,
                "no publication on the new server: {}",
                log()
            );
            std::thread::sleep(POLL);
        }
        let exited = child.try_wait().expect("read daemon exit");
        assert!(exited.is_none(), "still watching: {exited:?}\n{}", log());
        assert!(!log().contains("step mode"), "{}", log());
        // The ordinary stop.
        std::fs::remove_file(&meta).expect("request the ordinary stop");
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().expect("read daemon exit") {
                break status;
            }
            assert!(Instant::now() < deadline, "the daemon did not stop");
            std::thread::sleep(POLL);
        };
        assert!(status.success(), "{status}\n{}", log());
    }
}
