//! Frozen slice 1 acceptance draft. Real private tmux and real stepped daemon.
//! The test doubles stop at the vendor process and tmux capture I/O.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "integration fixtures own the private filesystem and process boundary"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ae::attention::Reason;
use ae::events::{AlertMeaning, Event};
use ae::json::Value;
use ae::time::Timestamp;

use super::cli::{OwnedChild, ae};
use super::seat_relaunch::Rig;
use super::watchdog_step::Stepper;

const SLOT: &str = "spawned.0";
const SEAT: &str = "scout";
const LAUNCH: &str = "22222222-2222-4222-8222-222222222222";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const TEXT: &str = "Login reached its time limit · Please run /login";
const WORD: &str = "needs you (login expired?)";
const MESSAGE: &str = "scout may have an expired login (provisional): check its pane, run /login there, then send it one message";
const SUSPECTED: &str = "login-suspected";
const RELEASED: &str = "login-released";
const FRAME: &str = include_str!("../fixtures/login-expiry/claude-login-expired-reconstructed.esc");
const HINT: &str =
    include_str!("../fixtures/login-expiry/claude-login-expired-hint-reconstructed.esc");
const FAKE: &str = include_str!("../fixtures/login-expiry/fake-claude.pl");
const TMUX_SHIM: &str = include_str!("../fixtures/login-expiry/tmux-read.pl");
const DONE: &str = "✻ Fake · done (0s)";
const SPINNER: &str = "✳ Thinking… (3s · esc to interrupt)";
const LIMIT: &str = "  ⎿  You've hit your session limit · resets 3pm";
const ECHO: &str = "\x1b[48;5;237m❯ \x1b[38;5;231mTest recovery turn\x1b[0m";
const BOUND: Duration = Duration::from_secs(15);
// Cadence stamped into `@ae_agents` for every stepped daemon except the nudge
// characterization. `parse_picker_agents` refuses a fact older than two of its
// own intervals, or more than one interval ahead of the reader. The cycle
// stamps that epoch before the pane work, and a stepped wait does not sleep
// this value. One second is shorter than that work on a loaded host, so the
// picker then rejects a fact the cycle just published. Nothing else in this
// file counts cycles against a one-second watchdog interval: nudge and stale
// periods are their own flags. Sixty seconds is the product default, so a fact
// still fails once it is older than two minutes, or more than a minute ahead.
const FACT_INTERVAL: &str = "60";

fn read(path: impl AsRef<std::path::Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + BOUND;
    while !ready() {
        assert!(Instant::now() < deadline, "did not observe {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn raw_frame(transcript: &str) -> String {
    let (_, rest) = FRAME.split_once('\n').expect("first transcript row");
    format!("{transcript}\n{rest}")
}

fn visible(frame: &str) -> String {
    let mut rows = Vec::new();
    for segment in ae::sgr::parse(frame) {
        rows.resize_with(rows.len().max(segment.line + 1), String::new);
        rows[segment.line].push_str(&segment.text);
    }
    rows.join("\n")
}

fn tmux_path() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH");
    std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("real executable tmux")
}

struct SeatRig {
    rig: Rig,
    pane: String,
    tool: &'static str,
}

impl SeatRig {
    fn new(tag: &str, tool: &'static str, frame: &str) -> Self {
        Self::profile(tag, tool, tool, frame)
    }

    fn profile(tag: &str, tool: &'static str, profile: &str, frame: &str) -> Self {
        let rig = Rig::new(tag);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.dir.join("send"))
            .expect("private watchdog delivery helper");
        let config = rig.scratch.join("config");
        let body = read(&config).replace("[workspace]\n", "[workspace]\nquota = off\n");
        fs::write(config, body).expect("private quota-off config");
        let script = rig.scratch.join(format!("{tool}.pl"));
        fs::write(
            script,
            FAKE.replace("__RIG__", &rig.scratch.to_string_lossy()),
        )
        .expect("replace only the private fake harness");
        fs::write(rig.scratch.join("frame"), frame).expect("first frame");
        let shell = format!(
            "env -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME={} AE_HOME={} CONFIG_FILE={} /bin/sh",
            rig.scratch.display(),
            rig.scratch.display(),
            rig.scratch.join("config").display()
        );
        let pane = rig.new_pane_running(SLOT, SEAT, &shell);
        rig.seat_rows(SLOT, SEAT, profile, tool);
        let meta_path = rig.dir.join("meta");
        let meta = format!(
            "{}session_id={UUID}\nlaunch_id.{SLOT}={LAUNCH}\nlaunch_time.{SLOT}={}\n",
            rig.meta(),
            Timestamp::now().epoch()
        );
        fs::write(meta_path, meta).expect("prove session and launch");
        assert!(
            rig.tmux(&["set-option", "-t", &rig.session, "@ae_session_uuid", UUID])
                .0,
            "bind the session the inventory reads"
        );
        let shim_dir = rig.scratch.join("shim");
        fs::create_dir(&shim_dir).expect("daemon-local shim dir");
        let shim = shim_dir.join("tmux");
        fs::write(&shim, TMUX_SHIM).expect("capture fault seam");
        fs::set_permissions(shim, fs::Permissions::from_mode(0o755)).expect("executable shim");
        if tool == "codex" {
            assert!(rig.tmux(&["resize-window", "-t", &pane, "-x", "80"]).0);
        }
        rig.start(&pane, SLOT, tool);
        let fixture = Self { rig, pane, tool };
        fixture.prove_frame(frame);
        fixture
    }

    fn prove_frame(&self, frame: &str) {
        self.prove_capture(frame, false);
    }

    fn start_lead(&self) {
        let rig = &self.rig;
        let home = format!("HOME={}", rig.scratch.display());
        let ae_home = format!("AE_HOME={}", rig.scratch.display());
        let config = format!("CONFIG_FILE={}", rig.scratch.join("config").display());
        assert!(
            rig.tmux(&[
                "respawn-pane",
                "-k",
                "-t",
                &rig.main_pane,
                "env",
                "-u",
                "CLAUDE_CONFIG_DIR",
                "-u",
                "CODEX_HOME",
                &home,
                &ae_home,
                &config,
                "/bin/sh",
            ])
            .0
        );
        rig.start(&rig.main_pane, "main", "opencode");
        assert!(rig.tool_pid(&rig.main_pane, "opencode").is_some());
    }

    fn prove_capture(&self, frame: &str, joined: bool) {
        let text = visible(frame);
        let rows: Vec<_> = text.lines().filter(|row| !row.trim().is_empty()).collect();
        let detail = format!("fixture bytes in the real pane for {}", self.rig.session);
        until(&detail, || {
            if read(self.rig.scratch.join("drawn-frame")) != frame {
                return false;
            }
            let capture = if joined {
                self.rig
                    .tmux(&["capture-pane", "-p", "-J", "-t", &self.pane])
                    .1
            } else {
                self.rig.capture(&self.pane)
            };
            rows.iter().all(|row| capture.contains(row.trim_end()))
        });
        assert!(self.rig.tmux(&["clear-history", "-t", &self.pane]).0);
    }

    fn draw(&self, frame: &str) {
        self.publish_frame(frame);
        self.prove_frame(frame);
    }

    fn publish_frame(&self, frame: &str) {
        let path = self.rig.scratch.join("frame");
        let next = path.with_extension("next");
        fs::write(&next, frame).expect("prepare raw frame");
        fs::rename(next, path).expect("publish raw frame");
    }

    fn daemon(&self, channel: &str, idle_nudges: bool) -> (Daemon<'_>, Stepper) {
        let mut shell_path = vec![self.rig.scratch.join("shim")];
        shell_path.extend(std::env::split_paths(
            &std::env::var_os("PATH").expect("PATH"),
        ));
        let path = std::env::join_paths(shell_path).expect("daemon-local PATH");
        let child = ae()
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&self.rig.dir)
            .args([
                "--interval",
                // The nudge characterization sleeps one second between steps.
                // Its proof-frame settle stays on that one-second cadence.
                // It never reads `@ae_agents`.
                if idle_nudges { "1" } else { FACT_INTERVAL },
                "--step-channel",
                channel,
                "--quota-every-secs",
                "1",
                "--idle-nudge-secs",
                if idle_nudges { "1" } else { "0" },
                "--stale-secs",
                if idle_nudges { "1" } else { "3600" },
                "--max-nudges",
                "2",
                "--tg-supervise-secs",
                "0",
            ])
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.scratch)
            .env("CONFIG_FILE", self.rig.scratch.join("config"))
            .env("PATH", path)
            .env("LOGEXP_REAL_TMUX", tmux_path())
            .env("LOGEXP_RIG", &self.rig.scratch)
            .env("LOGEXP_PANE", &self.pane)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(Stdio::null())
            .stderr(fs::File::create(self.rig.scratch.join("watchdog-stderr")).expect("daemon log"))
            .spawn()
            .expect("start real stepped watchdog");
        let daemon = Daemon {
            owner: self,
            channel: channel.to_owned(),
            child,
            stopped: false,
        };
        let mut steps = Stepper::new(&self.rig.sock, channel);
        steps.ready();
        (daemon, steps)
    }

    fn events(&self) -> Vec<Event> {
        ae::session::SessionRead::open(&self.rig.dir)
            .expect("read real journal")
            .events
    }

    fn seat_events(&self, action: &str) -> Vec<Event> {
        self.events()
            .into_iter()
            .filter(|event| {
                event.action == action
                    && (event.target_slot.value() == Some(SLOT)
                        || event.target.as_deref() == Some(SEAT))
            })
            .collect()
    }

    fn login_messages(&self) -> Vec<Event> {
        self.events()
            .into_iter()
            .filter(|event| {
                event.actor == "watchdog"
                    && event.action == "chat"
                    && event
                        .reference
                        .as_deref()
                        .is_some_and(|r| r.starts_with("login:"))
            })
            .collect()
    }

    fn counts(&self, suspected: usize, released: usize, messages: usize) {
        assert_eq!(
            self.seat_events(SUSPECTED).len(),
            suspected,
            "{}",
            self.rig.events()
        );
        assert_eq!(
            self.seat_events(RELEASED).len(),
            released,
            "{}",
            self.rig.events()
        );
        assert_eq!(
            self.login_messages().len(),
            messages,
            "{}",
            self.rig.events()
        );
    }

    fn list(&self, args: &[&str]) -> String {
        let (code, out, err) = self.rig.run_top(&self.rig.main_pane, args);
        assert_eq!(code, Some(0), "{err}\n{out}");
        out
    }

    fn captures(&self) -> String {
        read(self.rig.scratch.join("captures"))
    }

    fn set_failure(&self, kind: &str, on: bool) {
        let path = self.rig.scratch.join(kind);
        if on {
            fs::write(path, "").expect("set capture fault");
        } else {
            fs::remove_file(path).expect("clear capture fault");
        }
    }

    fn source_verdict(&self) -> ae::tmux::PickerAgent {
        self.verdict(SEAT)
    }

    fn verdict(&self, name: &str) -> ae::tmux::PickerAgent {
        let (ok, raw) = self.rig.tmux(&[
            "show-options",
            "-qv",
            "-t",
            &self.rig.session,
            ae::theme::AGENTS_OPTION,
        ]);
        assert!(ok, "read the emitted roster fact");
        ae::tmux::parse_picker_agents(raw.trim(), Timestamp::now().epoch())
            .expect("picker accepts the actual roster fact")
            .into_iter()
            .find(|agent| agent.name == name)
            .expect("find seat in the actual roster fact")
    }

    fn assert_suspected(&self) {
        let table = self.list(&["list"]);
        assert!(
            table
                .lines()
                .any(|row| row.contains(SEAT) && row.contains(WORD)),
            "{table}"
        );
    }

    fn append_event(&self, action: &str, summary: &str) {
        let event = Value::obj([
            ("ts", Value::str(Timestamp::now().to_string())),
            ("actor", Value::str("watchdog")),
            ("action", Value::str(action)),
            ("summary", Value::str(summary)),
            ("target", Value::str(SEAT)),
            ("target_slot", Value::str(SLOT)),
            ("target_session", Value::str(&self.rig.session)),
        ])
        .render();
        ae::store::open(&self.rig.dir)
            .append_event(&format!("{event}\n"))
            .expect("append addressed alert");
    }
}

struct Daemon<'a> {
    owner: &'a SeatRig,
    channel: String,
    child: OwnedChild,
    stopped: bool,
}

impl Daemon<'_> {
    fn stop(&mut self) {
        let rig = &self.owner.rig;
        let meta = rig.dir.join("meta");
        let bytes = fs::read(&meta).expect("save fixture meta");
        fs::remove_file(&meta).expect("request graceful daemon stop");
        assert!(rig.tmux(&["wait-for", "-S", &self.channel]).0);
        until("watchdog exit after the stop signal", || {
            self.child
                .try_wait()
                .expect("read watchdog status")
                .is_some()
        });
        assert!(
            self.child
                .try_wait()
                .expect("watchdog status")
                .is_some_and(|status| status.success())
        );
        self.stopped = true;
        fs::write(meta, bytes).expect("restore fixture meta");
    }
}

impl Drop for Daemon<'_> {
    fn drop(&mut self) {
        if self.stopped {
            return;
        }
        let rig = &self.owner.rig;
        let _ = fs::remove_file(rig.dir.join("meta"));
        let _ = rig.tmux(&["wait-for", "-S", &self.channel]);
        let deadline = Instant::now() + BOUND;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn confirmed_login_publishes_the_seat_and_one_owner_message_across_watchdog_restart() {
    let seat = SeatRig::new("lxstart", "claude", FRAME);
    let pid = seat
        .rig
        .tool_pid(&seat.pane, seat.tool)
        .expect("live Claude start");
    let (mut daemon, mut step) = seat.daemon("login-onset", false);
    seat.counts(0, 0, 0);
    assert!(
        !seat.captures().contains("styled"),
        "no styled read on the first sight"
    );
    step.step();
    seat.counts(1, 0, 1);
    assert_eq!(seat.login_messages()[0].summary.as_deref(), Some(MESSAGE));
    let reference = seat.login_messages()[0]
        .reference
        .clone()
        .expect("episode reference");
    let prefix = format!("login:{SLOT}:{LAUNCH}:");
    assert!(reference.starts_with(&prefix), "{reference}");
    assert!(reference[prefix.len()..].contains(':'), "{reference}");
    assert_eq!(
        seat.seat_events(SUSPECTED)[0].alert_meaning(),
        AlertMeaning::Undefined
    );
    assert_eq!(
        seat.captures()
            .lines()
            .filter(|line| *line == "styled joined=0 fail=0")
            .count(),
        1,
        "only the booking candidate takes the unjoined styled read"
    );
    seat.assert_suspected();
    assert_eq!(seat.source_verdict().state, "login");
    assert_eq!(seat.source_verdict().mark(), ae::theme::Mark::NeedsYou);
    assert_eq!(
        seat.verdict("lead").state,
        "dead",
        "the durable notice needs no lead"
    );
    step.steps(3);
    seat.counts(1, 0, 1);
    daemon.stop();
    drop(step);
    let (_again, mut step) = seat.daemon("login-restart", false);
    step.steps(2);
    assert_eq!(seat.rig.tool_pid(&seat.pane, seat.tool), Some(pid));
    seat.counts(1, 0, 1);
    assert_eq!(
        seat.login_messages()[0].reference.as_deref(),
        Some(reference.as_str())
    );
    assert_eq!(
        seat.captures()
            .lines()
            .filter(|line| line.starts_with("styled"))
            .count(),
        1
    );
    seat.assert_suspected();
}

#[test]
fn measured_hint_and_both_bullets_are_accepted() {
    for (tag, frame) in [
        ("lxhint", HINT.to_owned()),
        ("lxdot", FRAME.replace('⏺', "●")),
    ] {
        let seat = SeatRig::new(tag, "claude", &frame);
        let (_daemon, mut step) = seat.daemon("login-accepted", false);
        seat.counts(0, 0, 0);
        step.step();
        seat.counts(1, 0, 1);
        seat.assert_suspected();
    }
}

/// stockclaude: the expired login above the status line of any person, told once and ended by a later
/// answer. INFERRED: this look of Claude Code 2.1.358 comes from its 401 error
/// (`login-expiry/README.md`).
#[test]
fn anyclaude_an_expired_login_above_any_status_line_is_told_and_ends() {
    const STOCK: &str = include_str!(
        "../fixtures/login-expiry/claude-login-expired-status-80x24-2.1.358-reconstructed.esc"
    );
    let seat = SeatRig::new("lxany", "claude", STOCK);
    let (_daemon, mut step) = seat.daemon("login-any", false);
    step.steps(2);
    seat.counts(1, 0, 1);
    seat.assert_suspected();
    let row = "Please run /login\x1b[0m\n";
    let turn = format!("{row}\n❯ go on\n\n⏺ It works again.\n\n{DONE}\n");
    let hint = "\x1b[7mO\x1b[0;2mnce fixed, send a message";
    let answered = STOCK.replacen(row, &turn, 1).replacen(hint, "\x1b[7m ", 1);
    assert!(answered.contains(DONE) && !answered.contains(hint));
    seat.draw(&answered);
    step.steps(2);
    seat.counts(1, 1, 1);
}

#[test]
fn each_non_login_frame_is_rejected_on_two_reads() {
    let row = FRAME.lines().next().expect("reconstructed candidate row");
    let fence = "\u{60}\u{60}\u{60}";
    let controls = [
        ("indent", raw_frame(&format!("  {row}"))),
        ("code", raw_frame(&format!("{fence}\n{row}\n{fence}"))),
        ("done", raw_frame(&format!("{row}\n{DONE}"))),
        ("echo", raw_frame(&format!("{row}\n{ECHO}"))),
        ("spinner", raw_frame(&format!("{row}\n{SPINNER}"))),
        (
            "tool output",
            raw_frame(&format!("{row}\n  ⎿  synthetic result")),
        ),
        ("default", raw_frame(&format!("⏺ {TEXT}"))),
        (
            "different foreground",
            raw_frame(&format!("\x1b[38;5;220m⏺ \x1b[38;5;221m{TEXT}\x1b[0m")),
        ),
        (
            "longer",
            raw_frame(&format!("\x1b[38;5;220m⏺ {TEXT} once\x1b[0m")),
        ),
        (
            "shorter",
            raw_frame(&format!(
                "\x1b[38;5;220m⏺ {}\x1b[0m",
                TEXT.strip_suffix('n').expect("lopped suffix")
            )),
        ),
        (
            "prefixed",
            raw_frame(&format!("\x1b[38;5;220m⏺ Quoted: {TEXT}\x1b[0m")),
        ),
        (
            "401",
            raw_frame("\x1b[38;5;220m⏺ Please run /login · API Error: 401\x1b[0m"),
        ),
        (
            "expiry warning",
            raw_frame("\x1b[38;5;220m⏺ Your login expires in 3 days\x1b[0m"),
        ),
        (
            "expiry warning multi-digit",
            raw_frame("\x1b[38;5;220m⏺ Your login expires in 21 days\x1b[0m"),
        ),
        ("usage limit", raw_frame(LIMIT)),
        ("draft", FRAME.replace("❯\u{a0}\x1b[7m ", "❯ typed draft")),
        (
            "missing rule",
            FRAME.replacen(FRAME.lines().nth(2).expect("top rule"), "", 1),
        ),
        ("typed hint", HINT.replace("\x1b[7mO\x1b[0;2mnce", "Once")),
    ];
    let seat = SeatRig::new("lxreject", "claude", &raw_frame(DONE));
    let (_daemon, mut step) = seat.daemon("login-reject", false);
    for (kind, frame) in controls {
        seat.draw(&frame);
        step.steps(2);
        assert!(
            seat.seat_events(SUSPECTED).is_empty(),
            "{kind}: {}",
            seat.rig.events()
        );
        assert!(
            seat.login_messages().is_empty(),
            "{kind}: {}",
            seat.rig.events()
        );
    }
    assert!(
        seat.rig
            .tmux(&["resize-window", "-t", &seat.pane, "-x", "45"])
            .0
    );
    seat.publish_frame(FRAME);
    seat.prove_capture(FRAME, true);
    let joined = seat
        .rig
        .tmux(&["capture-pane", "-J", "-p", "-t", &seat.pane])
        .1;
    let physical = seat.rig.capture(&seat.pane);
    assert!(
        joined.contains(TEXT),
        "joined capture must retain the exact text: {joined}"
    );
    assert!(
        !physical.contains(TEXT),
        "physical capture must really split the row: {physical}"
    );
    step.steps(2);
    seat.counts(0, 0, 0);
    assert!(
        seat.rig
            .tmux(&["resize-window", "-t", &seat.pane, "-x", "200"])
            .0
    );
    seat.draw(&raw_frame(DONE));
    step.step();
    seat.draw(FRAME);
    step.steps(2);
    seat.counts(1, 0, 1);

    let other = SeatRig::new("lxother", "opencode", FRAME);
    let (_daemon, mut step) = other.daemon("login-other-tool", false);
    assert!(other.rig.tool_pid(&other.pane, "opencode").is_some());
    step.steps(2);
    other.counts(0, 0, 0);
}

#[test]
fn a_failed_middle_read_and_a_new_start_break_the_candidate_pair() {
    let seat = SeatRig::new("lxpair", "claude", FRAME);
    let (_daemon, mut step) = seat.daemon("login-consecutive", false);
    seat.counts(0, 0, 0);
    seat.set_failure("fail-capture", true);
    step.step();
    assert!(
        seat.captures()
            .lines()
            .any(|line| line == "plain joined=1 fail=1")
    );
    seat.set_failure("fail-capture", false);
    step.step();
    seat.counts(0, 0, 0);

    let pid = seat.rig.tool_pid(&seat.pane, seat.tool).expect("old start");
    seat.rig.kill_tools(&seat.pane);
    seat.rig.start(&seat.pane, SLOT, seat.tool);
    let new_pid = seat.rig.tool_pid(&seat.pane, seat.tool).expect("new start");
    assert_ne!(pid, new_pid, "same pane, different real process");
    step.step();
    seat.counts(0, 0, 0);
    step.step();
    seat.counts(1, 0, 1);
}

#[test]
fn a_failed_styled_confirmation_writes_nothing() {
    let seat = SeatRig::new("lxstyled", "claude", FRAME);
    let (_daemon, mut step) = seat.daemon("login-style-fault", false);
    seat.set_failure("fail-styled", true);
    step.step();
    assert!(
        seat.captures().contains("styled joined=0 fail=1"),
        "{}",
        seat.captures()
    );
    seat.counts(0, 0, 0);
    seat.set_failure("fail-styled", false);
    step.steps(2);
    seat.counts(1, 0, 1);
}

#[test]
fn only_recovery_evidence_releases_the_same_start() {
    let row = FRAME.lines().next().expect("reconstructed candidate row");
    for (tag, spinner_seen) in [("lxecho", false), ("lxspin", true)] {
        let seat = SeatRig::new(tag, "claude", FRAME);
        let (_daemon, mut step) = seat.daemon("login-release", false);
        step.step();
        seat.counts(1, 0, 1);
        for (kind, frame) in [
            ("missing", raw_frame("new but unproven transcript")),
            ("done alone", raw_frame(DONE)),
            (
                "modal",
                "Do you want to proceed?\n❯ 1. Yes\n  2. No\n".to_owned(),
            ),
            ("draft", FRAME.replace("❯\u{a0}\x1b[7m ", "❯ typed draft")),
        ] {
            seat.draw(&frame);
            step.step();
            assert!(
                seat.seat_events(RELEASED).is_empty(),
                "{kind}: {}",
                seat.rig.events()
            );
            seat.assert_suspected();
        }
        assert!(
            seat.rig
                .tmux(&["resize-window", "-t", &seat.pane, "-x", "45"])
                .0
        );
        step.step();
        seat.counts(1, 0, 1);
        assert!(
            seat.rig
                .tmux(&["resize-window", "-t", &seat.pane, "-x", "200"])
                .0
        );
        seat.set_failure("fail-capture", true);
        step.step();
        seat.counts(1, 0, 1);
        seat.set_failure("fail-capture", false);
        if spinner_seen {
            seat.draw(&raw_frame(&format!("{ECHO}\n{SPINNER}")));
            step.step();
            seat.counts(1, 0, 1);
            seat.draw(&raw_frame(&format!("{ECHO}\n{row}")));
            step.step();
            seat.draw(&raw_frame(&format!("{ECHO}\n{row}\n{DONE}")));
            step.step();
            seat.counts(1, 0, 1);
            seat.draw(&raw_frame(&format!("{ECHO}\n{SPINNER}")));
            step.step();
            seat.draw(&raw_frame(&format!("{ECHO}\n{DONE}")));
        } else {
            seat.draw(&raw_frame(&format!("{row}\n{ECHO}\n{DONE}")));
        }
        step.step();
        seat.counts(1, 1, 1);
        assert_eq!(
            seat.seat_events(RELEASED)[0].alert_meaning(),
            AlertMeaning::Undefined
        );
        assert!(!seat.list(&["list"]).contains(WORD));
        step.step();
        seat.counts(1, 1, 1);
    }
}

#[test]
fn login_alone_never_opens_a_usage_limit_or_scope_record() {
    let seat = SeatRig::new("lxlimit", "claude", FRAME);
    let (_daemon, mut step) = seat.daemon("login-not-limit", false);
    step.steps(3);
    seat.counts(1, 0, 1);
    for action in [
        "limit",
        "limit-wake",
        "limit-reset",
        ae::autoreseat::ATTEMPT_ACTION,
    ] {
        assert!(
            seat.seat_events(action).is_empty(),
            "{action}: {}",
            seat.rig.events()
        );
    }
    assert!(!seat.rig.scratch.join("vendorblock").exists());
    let suspected = seat.seat_events(SUSPECTED);
    assert_eq!(ae::events::limit_block_kind(&suspected[0]), None);
    seat.draw(&raw_frame(LIMIT));
    step.steps(2);
    assert_eq!(
        seat.seat_events("limit").len(),
        1,
        "ordinary limit control: {}",
        seat.rig.events()
    );
}

#[test]
fn login_and_ordinary_alerts_have_independent_lifetimes() {
    use ae::session::alert_reason_in;

    let row = FRAME.lines().next().expect("reconstructed candidate row");
    for (tag, action, clear, expected, alert_first) in [
        (
            "lxpra",
            "human-prompt",
            "human-prompt-cleared",
            Reason::Blocked,
            true,
        ),
        (
            "lxprb",
            "human-prompt",
            "human-prompt-cleared",
            Reason::Blocked,
            false,
        ),
        ("lxlma", "limit", "alert-cleared", Reason::Limit, true),
        ("lxlmb", "limit", "alert-cleared", Reason::Limit, false),
    ] {
        let seat = SeatRig::new(tag, "claude", FRAME);
        let alert = || {
            ae::session::SessionRead::open(&seat.rig.dir)
                .expect("read both folds through the real alert reader")
                .alert_reason_of(&seat.rig.session, SLOT, SEAT)
        };
        let earlier = if alert_first {
            seat.append_event(action, "independent fixture alert");
            assert_eq!(alert(), Some(expected));
            Some(
                seat.seat_events(action)
                    .pop()
                    .expect("earlier ordinary alert"),
            )
        } else {
            None
        };
        let (_daemon, mut step) = seat.daemon("login-orthogonal", false);
        step.step();
        seat.counts(1, 0, 1);
        let onset = seat.seat_events(SUSPECTED).pop().expect("actual onset");
        // The live watchdog can legitimately clear a synthetic prompt or limit
        // while reading another frame. Replay both orderings below with the
        // actual login records and no unrelated watcher clears.
        seat.append_event(action, "independent fixture alert alongside the login");
        let newer = seat
            .seat_events(action)
            .pop()
            .expect("newer ordinary alert");
        assert_eq!(alert(), Some(expected));
        seat.assert_suspected();
        seat.append_event(clear, "independent fixture clear");
        assert_eq!(alert(), None);
        seat.assert_suspected();

        seat.draw(&raw_frame(&format!("{row}\n{ECHO}\n{DONE}")));
        step.step();
        seat.counts(1, 1, 1);
        let release = seat.seat_events(RELEASED).pop().expect("actual release");
        let ordered = match earlier {
            Some(old) => vec![old, onset, release],
            None => vec![onset, newer, release],
        };
        assert_eq!(
            alert_reason_in(&ordered, &seat.rig.session, SLOT, SEAT),
            Some(expected),
            "only the ordinary alert owns its lifetime"
        );
        assert!(!seat.list(&["list"]).contains(WORD));
    }
}

fn keys(value: &Value) -> Vec<&str> {
    let Value::Obj(fields) = value else {
        panic!("expected object: {value:?}")
    };
    fields.iter().map(|(key, _)| key.as_str()).collect()
}

fn named<'a>(value: &'a Value, field: &str, name: &str) -> &'a Value {
    let Some(Value::Arr(rows)) = value.get(field) else {
        panic!("expected {field} array")
    };
    rows.iter()
        .find(|row| row.get_str("name") == Some(name))
        .expect("named list member")
}

#[test]
fn list_json_shape_and_reason_domain_remain_frozen() {
    let seat = SeatRig::new("lxjson", "claude", &raw_frame(DONE));
    seat.start_lead();
    assert!(
        seat.rig
            .tmux(&[
                "set-environment",
                "-t",
                &seat.rig.session,
                ae::tmux::OWNERSHIP_VARIABLE,
                &seat.rig.session,
            ])
            .0,
        "mark the private session as ae-owned"
    );
    let (_daemon, mut step) = seat.daemon("login-json", false);
    let digest = || ae::json::parse(&seat.list(&["list", "--json"])).expect("list JSON");
    let before = digest();
    seat.draw(FRAME);
    step.steps(2);
    seat.counts(1, 0, 1);
    let after = digest();

    for value in [&before, &after] {
        assert_eq!(value.get("schema_version"), Some(&Value::Num(2)));
        assert_eq!(
            keys(value),
            [
                "schema_version",
                "generated_at",
                "sessions",
                "inventory_complete"
            ]
        );
    }
    let old = named(&before, "sessions", &seat.rig.session);
    let new = named(&after, "sessions", &seat.rig.session);
    assert_eq!(keys(old), keys(new));
    assert_eq!(
        keys(new),
        [
            "name",
            "status",
            "uuid",
            "mode",
            "origin",
            "work_dir",
            "goal",
            "goal_set_epoch",
            "branch",
            "last_active_epoch",
            "needs_attention",
            "attention",
            "attention_rank",
            "unanswered",
            "agents",
            "coverage",
        ]
    );
    assert_eq!(old.get("attention"), Some(&Value::Null));
    assert_eq!(new.get_str("attention"), Some("blocked"));
    assert_eq!(new.get("attention_rank"), Some(&Value::Num(3)));
    let old_seat = named(old, "agents", SEAT);
    let new_seat = named(new, "agents", SEAT);
    assert_eq!(keys(old_seat), keys(new_seat));
    assert_eq!(
        keys(new_seat),
        [
            "ref",
            "alias",
            "name",
            "slot",
            "pane",
            "session_id",
            "alive",
            "observed",
            "state",
            "reason",
            "client",
            "account",
            "runtime",
            "conversation",
            "task",
            "background_task"
        ]
    );
    assert_eq!(old_seat.get("reason"), Some(&Value::Null));
    assert_eq!(new_seat.get_str("reason"), Some("blocked"));
    assert_eq!(new_seat.get("alive"), Some(&Value::Bool(true)));
    assert_eq!(new_seat.get("state"), old_seat.get("state"));
    for entry in [old, new] {
        assert_eq!(
            keys(entry.get("coverage").expect("coverage")),
            ["joined_live_seats", "live_seats", "unknown_seats"]
        );
        let agent = named(entry, "agents", SEAT);
        assert_eq!(
            keys(agent.get("runtime").expect("runtime")),
            ["model", "effort"]
        );
        for (key, expected) in [
            ("account", &["tool", "source"][..]),
            (
                "conversation",
                &["start", "cause", "prior", "current", "why"][..],
            ),
        ] {
            let value = agent.get(key).expect("always present");
            if value != &Value::Null {
                assert_eq!(keys(value), expected);
            }
        }
    }
    assert_eq!(
        Reason::BY_SEVERITY.map(Reason::as_str),
        [
            "dead",
            "stale",
            "waiting-user",
            "blocked",
            "limit",
            "throttled"
        ]
    );
    assert_eq!(Reason::BY_SEVERITY.map(Reason::rank), [6, 5, 4, 3, 3, 2]);
}

#[test]
fn login_verdict_word_is_provisional_and_uses_the_existing_format_version() {
    let word = ae::theme::seat_word("login");
    assert_eq!(word, WORD);
    assert_eq!(
        word.chars().count(),
        26,
        "all characters are single-cell ASCII"
    );
    assert!(word.is_ascii());
    assert!(!word.contains("limit") && !word.contains("exhausted"));
    assert_eq!(ae::theme::FORMAT_VERSION, "23");
}

#[test]
fn ten_real_periods_characterize_automatic_nudges_before_silence() {
    let seat = SeatRig::new("lxcount", "claude", &raw_frame(DONE));
    let submissions = seat.rig.scratch.join("submissions");
    fs::write(seat.rig.scratch.join("respond"), FRAME).expect("fake reply to every Enter");
    let (code, out, err) = seat.rig.run(ae::cli::SEND, &[SEAT, "login-calibration"]);
    assert_eq!(code, Some(0), "peer calibration: {out}\n{err}");
    until("a peer turn accepted by the fake", || {
        read(&submissions) == "calibration\n"
    });
    seat.prove_frame(FRAME);
    let (_daemon, mut step) = seat.daemon("login-nudge-count", true);
    let started = Instant::now();
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        step.step();
    }
    assert_eq!(step.cycles(), 10);
    assert!(started.elapsed() >= Duration::from_secs(10));
    let at = read(&submissions).lines().count();
    until("last submitted turn visibly answered", || {
        seat.rig
            .capture(&seat.pane)
            .contains(&format!("Synthetic turn {at}"))
    });
    let turns = read(submissions);
    let entered = turns.lines().filter(|line| *line == "automatic").count();
    assert_eq!(at, entered + 1);
    let journaled = seat.seat_events("nudge").len();
    println!(
        "10 real periods, max_nudges=2: journaled nudge events={journaled}, automatic Enters={entered}, displayed replies={at} including calibration"
    );
    assert_eq!((journaled, entered), (0, 0), "{}", seat.rig.events());
}

/// [`raw_frame`] of a finished turn with the model row Claude draws under its
/// box. Without that row the frame reads unknown, and the reminder of an unknown
/// frame never names own work.
fn idle_frame() -> String {
    let frame = raw_frame(DONE);
    let mode = frame.lines().last().expect("mode row");
    frame.replace(mode, &format!("🧠 fake-model ~/x\n{mode}"))
}

/// The spawner of the own-work nudge cells is the rig's scout, and the session's
/// main seat is its worker: the scout's fake harness is the one the daemon reads
/// as idle. The worker was spawned four hours ago and is done since three.
fn spawner_of_a_done_worker(tag: &str) -> SeatRig {
    let frame = idle_frame();
    assert_eq!(
        ae::harness_state::classify(&visible(&frame), ae::tool::ToolKind::Claude),
        ae::harness_state::HarnessState::Idle,
        "only a frame read as idle earns the nudge that names own work"
    );
    let seat = SeatRig::new(tag, "claude", &frame);
    seat.start_lead();
    let meta = seat.rig.dir.join("meta");
    // Zero confirmations: no done challenge to the worker shares the cycles.
    fs::write(&meta, read(&meta) + "done_confirmations=0\n").expect("no done challenges");
    for (hours, actor, action, key, value) in [
        (4, SEAT, "spawn", "target", "lead"),
        (3, "lead", "state", "ref", "done"),
    ] {
        let at = Timestamp::from_epoch(Timestamp::now().epoch() - hours * 3_600);
        let event = Value::obj([
            ("ts", Value::str(at.to_string())),
            ("actor", Value::str(actor)),
            ("action", Value::str(action)),
            (key, Value::str(value)),
            ("summary", Value::str("fixture")),
        ])
        .render();
        ae::store::open(&seat.rig.dir)
            .append_event(&format!("{event}\n"))
            .expect("append fixture record");
    }
    seat
}

/// The bodies of the first two idle nudges, one second and one cycle per step.
fn two_nudges(seat: &SeatRig, step: &mut Stepper) -> Vec<String> {
    for _ in 0..40 {
        std::thread::sleep(Duration::from_secs(1));
        step.step();
        let nudges = seat.seat_events("nudge");
        if nudges.len() == 2 {
            return nudges.iter().map(|event| body_of(seat, event)).collect();
        }
    }
    panic!("no two idle nudges: {}", seat.rig.events());
}

fn body_of(seat: &SeatRig, event: &Event) -> String {
    event
        .body_file
        .as_deref()
        .map(|body| read(seat.rig.dir.join(body)))
        .unwrap_or_default()
}

/// #18: the idle nudge names a finished worker as `ae list` does, every time,
/// and nobody else hears of it.
#[test]
fn every_idle_nudge_names_the_spawners_done_worker_and_nobody_else_is_told() {
    let seat = spawner_of_a_done_worker("lxdone");
    let (_daemon, mut step) = seat.daemon("login-done-words", true);
    for text in two_nudges(&seat, &mut step) {
        assert!(
            text.contains("ae still shows you 1 done, not retired (oldest 3h) — "),
            "{text}"
        );
        assert!(!text.contains("waiting on"), "{text}");
    }
    for event in seat.events() {
        if event.actor != "watchdog" {
            continue;
        }
        assert_ne!(event.action, "chat", "no chat line: {event:?}");
        if event.target.as_deref() == Some("lead") {
            let told = format!(
                "{} {}",
                event.summary.as_deref().unwrap_or_default(),
                body_of(&seat, &event)
            );
            assert!(
                event.action != "nudge" && !told.contains("not retired"),
                "nothing to the worker: {event:?} {told}"
            );
        }
    }
}

/// #18: a journal that lost a record gives the old words in the nudge too.
#[test]
fn an_idle_nudge_over_a_damaged_journal_keeps_the_old_own_work_words() {
    let seat = spawner_of_a_done_worker("lxlost");
    fs::OpenOptions::new()
        .append(true)
        .open(seat.rig.dir.join("events.jsonl"))
        .and_then(|mut journal| std::io::Write::write_all(&mut journal, b"not a record\n"))
        .expect("damage the journal");
    let (_daemon, mut step) = seat.daemon("login-lost-words", true);
    for text in two_nudges(&seat, &mut step) {
        assert!(
            text.contains("ae still shows you waiting on 1 spawn — "),
            "{text}"
        );
        assert!(!text.contains("not retired"), "{text}");
    }
}

#[test]
fn overview_hash_tracks_the_login_even_when_attention_is_already_blocked() {
    use ae::digest::Status;
    use ae::harness_state::HarnessState;
    use ae::session::{AgentRuntime, SessionRuntime};

    let seat = SeatRig::new("lxhash", "claude", &raw_frame(DONE));
    seat.start_lead();
    let mut runtime = SessionRuntime::new(Status::Running);
    runtime.agents.push(AgentRuntime {
        pane_id: Some(seat.pane.clone()),
        slot: SLOT.to_owned(),
        alive: Some(true),
        alert: Some(Reason::Blocked),
        observed: HarnessState::Idle,
    });
    let now = Timestamp::from_epoch(Timestamp::now().epoch() + 120);
    let sample = || {
        let entry = ae::session::entry_for(&seat.rig.dir, &seat.rig.session, &runtime, now, 0);
        assert_eq!(entry.attention, Some(Reason::Blocked));
        let card = ae::brief::card_for(&entry, &seat.rig.dir, None, false, now, None);
        ae::overview::semantic_hash(&[card], "orchestrator")
    };
    let (_daemon, mut step) = seat.daemon("login-overview-hash", false);
    let before = sample();
    seat.draw(FRAME);
    step.steps(2);
    seat.counts(1, 0, 1);
    let during = sample();
    assert_ne!(
        during, before,
        "onset matters with the same attention value"
    );
    step.step();
    assert_eq!(sample(), during);

    let row = FRAME.lines().next().expect("reconstructed candidate row");
    seat.draw(&raw_frame(&format!("{row}\n{ECHO}\n{DONE}")));
    step.step();
    seat.counts(1, 1, 1);
    assert_eq!(sample(), before, "only the login detail changed");
}

#[test]
fn declarations_and_own_activity_do_not_clear_a_standing_login() {
    let seat = SeatRig::new("lxown", "claude", FRAME);
    let (_daemon, mut step) = seat.daemon("login-own-activity", false);
    step.step();
    seat.counts(1, 0, 1);
    for state in ["working", "done"] {
        let event = Value::obj([
            ("ts", Value::str(Timestamp::now().to_string())),
            ("actor", Value::str(SEAT)),
            ("actor_slot", Value::str(SLOT)),
            ("actor_session", Value::str(&seat.rig.session)),
            ("action", Value::str("state")),
            ("ref", Value::str(state)),
        ])
        .render();
        ae::store::open(&seat.rig.dir)
            .append_event(&format!("{event}\n"))
            .expect("append actual state syntax");
        seat.assert_suspected();
    }
    let event = Value::obj([
        ("ts", Value::str(Timestamp::now().to_string())),
        ("actor", Value::str(SEAT)),
        ("action", Value::str("chat")),
        ("summary", Value::str("synthetic own activity")),
    ])
    .render();
    ae::store::open(&seat.rig.dir)
        .append_event(&format!("{event}\n"))
        .expect("append own activity");
    seat.assert_suspected();
    seat.counts(1, 0, 1);
}

fn sample_quota(rig: &Rig, name: &str, used: u8) {
    let home = rig.scratch.join(name);
    fs::create_dir_all(&home).expect("own scratch profile home");
    let now = Timestamp::now().epoch();
    fs::write(
        home.join(".claude.json"),
        format!(
            r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","group":"weekly_all","percent":{used},"resets_at":"{}","scope":null}}]}}}}}}"#,
            now * 1_000,
            Timestamp::from_epoch(now + 86_400)
        ),
    )
    .expect("local quota cache only");
}

fn append_move_record(rig: &Rig, at: i64, action: &str, reference: &str, summary: &str) {
    let event = Value::obj([
        ("ts", Value::str(Timestamp::from_epoch(at).to_string())),
        ("actor", Value::str("watchdog")),
        ("action", Value::str(action)),
        ("target", Value::str(SEAT)),
        ("target_slot", Value::str(SLOT)),
        ("target_session", Value::str(&rig.session)),
        ("ref", Value::str(reference)),
        ("summary", Value::str(summary)),
    ])
    .render();
    ae::store::open(&rig.dir)
        .append_event(&format!("{event}\n"))
        .expect("seed a valid preexisting automatic episode");
}

fn move_frame(row: &str) -> String {
    let rule = "─".repeat(60);
    format!("{row}\n{rule}\n❯ \n{rule}\n🧠 Opus 5 · fake\n⏵⏵ accept edits on\n")
}

fn plant_move_transcript(rig: &Rig) {
    let id = "33333333-3333-4333-8333-333333333333";
    let prefix = format!("harness_session.{SLOT}=");
    let mut meta = rig.meta();
    if let Some(old) = meta.lines().find(|row| row.starts_with(&prefix)) {
        meta = meta.replacen(old, &format!("{prefix}claude:{id}"), 1);
    } else {
        writeln!(meta, "{prefix}claude:{id}").expect("record synthetic transcript id");
    }
    fs::write(rig.dir.join("meta"), meta).expect("record fixture transcript");
    let work = rig
        .scratch
        .join("work")
        .canonicalize()
        .expect("scratch project");
    write_claude_transcript(rig, id, &work);
}

fn write_claude_transcript(rig: &Rig, id: &str, work: &Path) {
    let project = rig
        .scratch
        .join("home-a/projects")
        .join(ae::carry::project_key(work));
    fs::create_dir_all(&project).expect("scratch transcript store");
    fs::write(
        project.join(format!("{id}.jsonl")),
        b"{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n",
    )
    .expect("write synthetic transcript");
}

#[test]
fn a_latched_source_holds_each_due_automatic_move() {
    let idle = move_frame(DONE);
    for suspect in [false, true] {
        for (kind, live_frame, used) in [
            ("limit", "  ⎿  You've hit your session limit", 20_u8),
            ("headroom", DONE, 98),
            ("return", DONE, 20),
        ] {
            let seat = SeatRig::profile(
                &format!("lx{kind}{}", u8::from(suspect)),
                "claude",
                "claude-a",
                if suspect { FRAME } else { &idle },
            );
            let (mut initial, mut step) = seat.daemon("login-before-auto", false);
            step.step();
            seat.counts(usize::from(suspect), 0, usize::from(suspect));
            initial.stop();
            drop(step);

            if kind == "return" {
                let old = Timestamp::now().epoch() - 60;
                let key = Timestamp::from_epoch(old).to_string();
                let cause = "headroom 98% weekly_all 7d";
                append_move_record(&seat.rig, old, "auto-reseat-headroom", "", cause);
                append_move_record(
                    &seat.rig,
                    old + 1,
                    "auto-reseat",
                    &key,
                    &format!("from fake-claude-b to fake-claude-a ({cause})"),
                );
                append_move_record(
                    &seat.rig,
                    old + 2,
                    "reseat",
                    "",
                    "reseated scout (pane %1, slot spawned.0) to fake-claude-a, seed submitted [from fake-claude-b to fake-claude-a, prior none]",
                );
                append_move_record(
                    &seat.rig,
                    old + 3,
                    "auto-reseat-done",
                    "fake-claude-b",
                    &format!("to fake-claude-a, seeded ({cause})"),
                );
                assert!(
                    ae::autoreseat::chain(&seat.events(), &seat.rig.session, SLOT, SEAT)
                        .is_some_and(|chain| chain.origin == "fake-claude-b"),
                    "fixture really opens the return route: {}",
                    seat.rig.events()
                );
            }
            let historical_moves = seat.seat_events(ae::autoreseat::DONE_ACTION).len();
            let historical_attempts = seat.seat_events(ae::autoreseat::ATTEMPT_ACTION).len();
            let config = seat.rig.scratch.join("config");
            let body = read(&config).replace("quota = off\n", "");
            fs::write(
                config,
                format!("{body}auto_reseat = on\nauto_reseat_grace_secs = 0\nauto_reseat_at = 95\n[auto_reseat]\nfake-claude-a = fake-claude-b\n"),
            )
            .expect("enable only the private source/destination pair");
            sample_quota(&seat.rig, "home-a", used);
            sample_quota(&seat.rig, "home-b", 10);
            plant_move_transcript(&seat.rig);
            seat.draw(&move_frame(live_frame));
            let source = seat.rig.tool_pid(&seat.pane, "claude");
            assert!(source.is_some());
            let (_daemon, mut step) = seat.daemon("login-auto-due", false);
            if suspect {
                let holds = || {
                    seat.seat_events(ae::autoreseat::HELD_ACTION)
                        .into_iter()
                        .any(|event| {
                            event.summary.is_some_and(|summary| {
                                summary.contains("login")
                                    && (summary.contains("suspected")
                                        || summary.contains("expired?"))
                            })
                        })
                };
                assert!(
                    step.step_until_within(BOUND, holds).is_some(),
                    "{kind} must name the login hold: {}",
                    seat.rig.events()
                );
                assert_eq!(
                    seat.seat_events(ae::autoreseat::ATTEMPT_ACTION).len(),
                    historical_attempts
                );
                assert_eq!(
                    seat.seat_events(ae::autoreseat::DONE_ACTION).len(),
                    historical_moves
                );
                assert_eq!(seat.rig.meta_row("profile.spawned.0"), "fake-claude-a");
                assert_eq!(seat.rig.tool_pid(&seat.pane, "claude"), source);
            } else {
                assert!(
                    step.step_until_within(BOUND, || {
                        seat.seat_events(ae::autoreseat::ATTEMPT_ACTION).len() > historical_attempts
                    })
                    .is_some(),
                    "{kind} due control did not reach an attempt: {}\n{}",
                    seat.rig.events(),
                    read(seat.rig.scratch.join("watchdog-stderr"))
                );
                if kind == "return" {
                    assert_eq!(seat.seat_events("auto-reseat-return").len(), 1);
                }
            }
        }
    }
}

fn lifecycle_command(rig: &Rig) -> super::cli::Runner {
    let mut command = ae();
    command
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("AE_SENDER_OVERRIDE");
    command
}

#[test]
fn retire_and_different_login_end_the_seat_detail_but_same_login_carries_it() {
    for retire in [false, true] {
        let seat = SeatRig::profile("lxs4", "claude", "claude-a", FRAME);
        fs::create_dir_all(seat.rig.scratch.join("home-a")).expect("source home");
        fs::create_dir_all(seat.rig.scratch.join("home-b")).expect("different home");
        let (mut daemon, mut step) = seat.daemon("login-s4-before", false);
        step.step();
        seat.counts(1, 0, 1);
        let old_pid = seat
            .rig
            .tool_pid(&seat.pane, "claude")
            .expect("source start");
        daemon.stop();
        drop(step);
        let idle = move_frame(DONE);
        seat.draw(&idle);
        seat.rig.kill_tools(&seat.pane);
        seat.rig.start(&seat.pane, SLOT, "claude");
        let new_pid = seat.rig.tool_pid(&seat.pane, "claude").expect("restart");
        assert_ne!(old_pid, new_pid);
        let (_daemon, mut step) = seat.daemon("login-s4-after", false);
        step.steps(2);
        seat.counts(1, 0, 1);
        seat.assert_suspected();

        let mut command = lifecycle_command(&seat.rig);
        if retire {
            command.arg(ae::cli::RETIRE).arg(&seat.rig.dir).arg(SEAT);
        } else {
            // _run records the restart's id, while the fake CLI only draws.
            let recorded = seat.rig.meta_row(&format!("harness_session.{SLOT}"));
            let id = recorded.strip_prefix("claude:").unwrap_or(&recorded);
            assert!(
                id.len() == 36
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-'),
                "restart recorded a Claude conversation id: {recorded:?}"
            );
            // Account carry keys the recorded path, including any symlink.
            let work = seat.rig.meta_row("work_dir");
            write_claude_transcript(&seat.rig, id, Path::new(&work));
            command.args([
                "reseat",
                &seat.rig.session,
                SEAT,
                "--using",
                "fake-claude-b",
            ]);
        }
        let result = command.output().expect("ordinary seat lifecycle");
        assert!(
            result.status.success(),
            "{}\n{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
            seat.rig.events()
        );
        step.step();
        if retire {
            assert!(seat.rig.meta_row("seat.spawned.0").is_empty());
        } else {
            assert_eq!(seat.rig.meta_row("profile.spawned.0"), "fake-claude-b");
            assert!(
                seat.rig
                    .meta_row("config_home.spawned.0")
                    .ends_with("/home-b"),
                "{}",
                seat.rig.meta()
            );
            assert_ne!(seat.rig.tool_pid(&seat.pane, "claude"), Some(new_pid));
            assert_eq!(seat.seat_events(RELEASED).len(), 1);
        }
        assert!(!seat.list(&["list"]).contains(WORD));
        assert_eq!(seat.login_messages().len(), 1);
    }
}

#[test]
fn resume_retention_preserves_a_standing_login_past_the_trim_window() {
    for cleanly_released in [false, true] {
        let seat = SeatRig::profile("lxtrim", "claude", "claude-a", FRAME);
        let config = seat.rig.scratch.join("config");
        let resume_config = read(&config).replace(
            "[workspace]\n",
            "[roster]\nlead = fake-opencode\n[workspace]\n",
        );
        fs::write(config, resume_config).expect("bind the recorded solo main for real resume");
        let (mut daemon, mut step) = seat.daemon("login-trim-before", false);
        step.step();
        seat.counts(1, 0, 1);
        if cleanly_released {
            let row = FRAME.lines().next().expect("reconstructed first row");
            seat.draw(&raw_frame(&format!("{row}\n{ECHO}\n{DONE}")));
            step.step();
            seat.counts(1, 1, 1);
        }
        daemon.stop();
        drop(step);

        let mut filler = String::new();
        for index in 0..1005 {
            let record = Value::obj([
                ("ts", Value::str(Timestamp::now().to_string())),
                ("actor", Value::str("human")),
                ("action", Value::str("chat")),
                ("summary", Value::str(format!("trim-filler-{index}"))),
            ]);
            writeln!(filler, "{}", record.render()).expect("build parsed filler record");
        }
        ae::store::open(&seat.rig.dir)
            .append_event(&filler)
            .expect("append newer complete chat lines");
        let events = seat.events();
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    event
                        .summary
                        .as_deref()
                        .is_some_and(|summary| summary.starts_with("trim-filler-"))
                })
                .count(),
            1005
        );
        // Resume the scratch session on the same explicit private server.
        assert!(seat.rig.tmux(&["new-session", "-d", "-s", "trim-keeper"]).0);
        assert!(seat.rig.tmux(&["kill-session", "-t", &seat.rig.session]).0);
        let result = lifecycle_command(&seat.rig)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg(ae::cli::LAUNCH)
            .args([
                "--home",
                &seat.rig.scratch.to_string_lossy(),
                "--cwd",
                &seat.rig.scratch.join("work").to_string_lossy(),
                "--global",
                &seat.rig.scratch.join("config").to_string_lossy(),
                "--server-kind",
                "socket",
                "--server",
                &seat.rig.sock.to_string_lossy(),
                "--no-attach",
                "--no-autostart",
                "--",
                "--local",
                &seat.rig.session,
            ])
            .output()
            .expect("resume through the normal launch path");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let kept = seat.events();
        assert!(
            !kept
                .iter()
                .any(|event| event.summary.as_deref() == Some("trim-filler-0")),
            "resume really cut past the suspect row"
        );
        assert_eq!(
            seat.seat_events(SUSPECTED).len(),
            usize::from(!cleanly_released)
        );
    }
}

const EXPIRED: &str = "Your access token could not be refreshed because your refresh token has expired. Please log out and sign in again.";
const GENERIC: &str = "Your access token could not be refreshed. Please log out and sign in again.";
const IDLE: &str = "› \x1b[2mAsk Codex to do anything\x1b[0m";
const WORK: &str = "• Working (3s • esc to interrupt)";
const FINISH: &str = "  Worked for <1s • 12:15";

fn codex_frame(output: &str) -> String {
    let rule = "─".repeat(80);
    format!("{output}\n\n{rule}\n{IDLE}\n{rule}\n  GPT-6.2 Sol high · ~/work\n")
}

fn error_cell(text: &str) -> String {
    format!("\x1b[31m■ {text}\x1b[0m")
}

#[test]
fn codexlogin161_a_refresh_failure_is_told_once_and_a_new_turn_releases_it() {
    let wrapped = EXPIRED.replace(" because ", "\nbecause ");
    let row = error_cell(&wrapped.replace(". Please", ".\nPlease"));
    let frame = codex_frame(&format!("› go\n\n{row}"));
    let seat = SeatRig::new("lxcode", "codex", &frame);
    // Count the decision before the fake composer can refuse the paste.
    let send = seat.rig.dir.join("send");
    fs::remove_file(&send).expect("unlink the private helper before writing");
    fs::write(
        &send,
        "#!/bin/sh\necho \"${_AE_EVENT_ACTION:-none} $1\" >> \"$(dirname \"$0\")/calls\"\n",
    )
    .expect("record the watchdog attempts");
    fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).expect("executable recorder");
    crate::warm::script(&send);
    let nudges = || {
        read(seat.rig.dir.join("calls"))
            .lines()
            .filter(|line| *line == "nudge scout")
            .count()
    };
    let (_daemon, mut step) = seat.daemon("codex-login", true);
    seat.counts(0, 0, 0);
    step.step();
    seat.counts(1, 0, 1);
    let before = nudges();
    let refused = seat.seat_events("delivery-abandoned").len();
    seat.assert_suspected();
    let notice = seat.login_messages()[0].summary.clone().expect("text");
    assert!(notice.contains("codex login"), "{notice}");
    assert!(notice.contains("one message"), "{notice}");
    for wrong in ["/login", "ae refresh", "access token"] {
        assert!(!notice.contains(wrong), "{notice}");
    }
    std::thread::sleep(Duration::from_secs(1));
    step.steps(2);
    assert_eq!(nudges(), before, "{}", seat.rig.events());
    assert_eq!(seat.seat_events("delivery-abandoned").len(), refused);
    assert!(seat.seat_events("nudge").is_empty());
    assert!(read(seat.rig.scratch.join("submissions")).is_empty());
    let echo = "› try again";
    seat.draw(&codex_frame(&format!("{echo}\n{row}\n{FINISH}")));
    step.step();
    seat.counts(1, 0, 1);
    seat.draw(&codex_frame(&format!("{echo}\n{WORK}")));
    step.step();
    seat.counts(1, 0, 1);
    let done = codex_frame(&format!("{echo}\n• ready\n{FINISH}"));
    seat.draw(&done.replace(IDLE, "› still typing"));
    step.step();
    seat.counts(1, 0, 1);
    seat.draw(&done);
    step.step();
    seat.counts(1, 1, 1);
    assert!(!seat.list(&["list"]).contains(WORD));
    let released = nudges();
    for _ in 0..5 {
        std::thread::sleep(Duration::from_secs(1));
        step.step();
        if nudges() > released {
            return;
        }
    }
    panic!(
        "the same seat must earn a nudge after release: {}",
        seat.rig.events()
    );
}

#[test]
fn codexlogin161_text_without_a_proven_error_cell_stays_quiet() {
    let text = GENERIC;
    let row = error_cell(text);
    let frame = codex_frame(&row);
    let seat = SeatRig::new("lxquote", "codex", &codex_frame("• ready"));
    let (_daemon, mut step) = seat.daemon("codex-quotes", false);
    for other in [
        frame.replace('─', " "),
        codex_frame(&format!("› {text}")),
        codex_frame(&format!(" {row}")),
        codex_frame(&format!("■ {text}")),
        codex_frame(&row.replace("Please", "\x1b[32mPlease")),
        codex_frame(&error_cell(&format!("{text}!"))),
        codex_frame(&error_cell("Your access token could not be refreshed.")),
        codex_frame(&format!("{row}\nmore")),
        codex_frame(&format!("{row}\n{WORK}")),
        frame.replace("\x1b[2m", ""),
        frame.replace(IDLE, "› typed"),
    ] {
        seat.draw(&other);
        step.steps(2);
        seat.counts(0, 0, 0);
    }
    seat.draw(&frame);
    step.steps(2);
    seat.counts(1, 0, 1);
}

#[test]
fn codexlogin161_a_new_recorded_login_source_ends_the_mark() {
    let seat = SeatRig::new("lxsource", "codex", &codex_frame(&error_cell(GENERIC)));
    let record = |name| {
        let home = seat.rig.scratch.join(name);
        fs::create_dir_all(home.join("sessions")).expect("private store");
        ae::meta::rewrite(&seat.rig.dir, "config_home.spawned.0", home.to_str()).expect("store");
    };
    record("first");
    ae::meta::rewrite(&seat.rig.dir, "config_home_base.spawned.0", None).expect("explicit home");
    ae::meta::rewrite(&seat.rig.dir, "harness_session.spawned.0", Some(UUID)).expect("id");
    let (_daemon, mut step) = seat.daemon("codex-source", false);
    step.step();
    seat.counts(1, 0, 1);
    seat.draw(&codex_frame(FINISH));
    step.step();
    seat.counts(1, 0, 1);
    record("other");
    step.step();
    seat.counts(1, 1, 1);
}

fn report_turn(seat: &SeatRig, n: u32, prompt: &str, class: &str) {
    let dir = seat.rig.dir.join(format!("hookstate/{SLOT}.{LAUNCH}"));
    fs::create_dir_all(&dir).expect("hook folder");
    let pid = seat.rig.tool_pid(&seat.pane, "claude").expect("seat");
    let phase = if class.is_empty() { "ended" } else { "failed" };
    let id = seat.rig.meta_row(&format!("harness_session.{SLOT}"));
    let at = Timestamp::now().epoch() * 1000;
    let row = format!(
        r#"{{"v":1,"n":{n},"pid":{pid},"session":"{id}","prompt":"{prompt}","phase":"{phase}","class":"{class}","at":{at}}}"#
    );
    fs::write(dir.join("tmp"), row).expect("record");
    fs::rename(dir.join("tmp"), dir.join("state")).expect("publish");
}

fn reported(tag: &str, class: &str, used: u8, moves: bool, on: bool) -> SeatRig {
    let seat = SeatRig::profile(tag, "claude", "claude-a", &move_frame(DONE));
    let rig = &seat.rig;
    let cfg = rig.scratch.join("config");
    let mut body = read(&cfg).replace("quota = off\n", "");
    if moves {
        body.push_str("auto_reseat = on\nauto_reseat_grace_secs = 0\n[auto_reseat]\nfake-claude-a = fake-claude-b\n");
    }
    if on {
        body.push_str("[features]\nhookstate = on\n");
    }
    fs::write(cfg, body).expect("fixture switches");
    sample_quota(rig, "home-a", used);
    sample_quota(rig, "home-b", 10);
    let id = "33333333-3333-4333-8333-333333333333";
    ae::meta::rewrite(&rig.dir, &format!("harness_session.{SLOT}"), Some(id)).expect("bind");
    let work = rig.scratch.join("work").canonicalize().expect("project");
    write_claude_transcript(rig, id, &work);
    report_turn(&seat, 2, UUID, class);
    seat
}

fn limit_chats(seat: &SeatRig) -> usize {
    seat.events()
        .iter()
        .filter(|e| {
            e.action == "chat"
                && e.reference
                    .as_deref()
                    .is_some_and(|key| key.starts_with("limit:"))
        })
        .count()
}

#[test]
fn asklimit165_l1_a_rate_error_with_room_neither_tells_nor_moves() {
    let seat = reported("alfree", "limit", 20, true, true);
    let pid = seat.rig.tool_pid(&seat.pane, "claude").expect("source");
    let (_daemon, mut step) = seat.daemon("al-free", false);
    step.steps(5);
    let snapshot = read(seat.rig.dir.join("hookstate.json"));
    assert!(snapshot.contains(r#""state":"failed""#), "{snapshot}");
    assert!(seat.seat_events("limit").is_empty());
    assert_eq!(limit_chats(&seat), 0);
    assert!(seat.seat_events(ae::autoreseat::ATTEMPT_ACTION).is_empty());
    assert_eq!(seat.rig.tool_pid(&seat.pane, "claude"), Some(pid));
    // The same account can move on actual screen proof.
    seat.draw(&move_frame("  ⎿  You've hit your session limit"));
    assert!(
        step.step_until_within(BOUND, || {
            !seat.seat_events(ae::autoreseat::ATTEMPT_ACTION).is_empty()
        })
        .is_some(),
        "{}",
        seat.rig.events()
    );
}

#[test]
fn asklimit165_l2_the_spent_account_and_the_screen_share_one_limit() {
    let seat = reported("alspent", "limit", 100, false, true);
    let (_daemon, mut step) = seat.daemon("al-spent", false);
    step.steps(3);
    assert_eq!(seat.seat_events("limit").len(), 1, "{}", seat.rig.events());
    assert_eq!(limit_chats(&seat), 1);
    seat.draw(&raw_frame(LIMIT));
    step.steps(3);
    assert_eq!(seat.seat_events("limit").len(), 1);
    assert_eq!(limit_chats(&seat), 1);
}

#[test]
fn asklimit165_l4_one_login_until_a_later_ended_turn() {
    let seat = reported("allogin", "login", 20, false, true);
    let (_daemon, mut step) = seat.daemon("al-login", false);
    seat.counts(0, 0, 0);
    step.step();
    seat.counts(1, 0, 1);
    assert_eq!(seat.login_messages()[0].summary.as_deref(), Some(MESSAGE));
    seat.draw(FRAME);
    step.steps(3);
    seat.counts(1, 0, 1);
    let onset = seat.seat_events(SUSPECTED)[0].ts.epoch();
    until("a later turn", || Timestamp::now().epoch() > onset);
    // SessionStart also writes ended, but no prompt ran.
    report_turn(&seat, 3, "", "");
    step.steps(2);
    seat.counts(1, 0, 1);
    report_turn(&seat, 4, "44444444-4444-4444-8444-444444444444", "");
    step.steps(2);
    seat.counts(1, 1, 1);
    // The very same styled login row is still on the screen.
    step.steps(4);
    seat.counts(1, 1, 1);
    let ended = Timestamp::now().epoch();
    until("a newer failure", || Timestamp::now().epoch() > ended);
    report_turn(&seat, 5, "55555555-5555-4555-8555-555555555555", "login");
    step.step();
    seat.counts(1, 1, 1);
    step.step();
    seat.counts(2, 1, 2);
    let second = seat.seat_events(SUSPECTED)[1].ts.epoch();
    until("another completed turn", || {
        Timestamp::now().epoch() > second
    });
    report_turn(&seat, 6, "66666666-6666-4666-8666-666666666666", "");
    step.steps(2);
    seat.counts(2, 2, 2);
    // A new submitted prompt above the same warning is fresh screen evidence.
    seat.draw(&format!("{ECHO}\n{FRAME}"));
    step.steps(2);
    seat.counts(3, 2, 3);
}

#[test]
fn asklimit165_l6_without_the_switch_the_record_counts_for_neither_path() {
    let seat = reported("aloff", "limit", 100, false, false);
    let (_daemon, mut step) = seat.daemon("al-off", false);
    step.steps(3);
    assert!(seat.seat_events("limit").is_empty());
    assert_eq!(limit_chats(&seat), 0);
    report_turn(&seat, 3, UUID, "login");
    step.steps(3);
    seat.counts(0, 0, 0);
}
