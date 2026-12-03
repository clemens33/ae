//! Supplemental to the frozen login expiry acceptance: the races between a
//! suspected login and everything that moves or ends the seat. Real legs, a real
//! stepped watchdog and a real private tmux, with its own copies of the frozen
//! suite's fixture helpers.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures own their private Rig stores, server and fake harness"
)]

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use ae::autoreseat::{ATTEMPT_ACTION, DONE_ACTION, HELD_ACTION};
use ae::events::Event;
use ae::time::Timestamp;

use super::cli::OwnedChild;
use super::seat_relaunch::Rig;
use super::watchdog_step::Stepper;

const SLOT: &str = "spawned.0";
const SEAT: &str = "scout";
const LAUNCH: &str = "22222222-2222-4222-8222-222222222222";
const UUID: &str = "11111111-1111-4111-8111-111111111111";
const SUSPECTED: &str = "login-suspected";
const RELEASED: &str = "login-released";
const FRAME: &str = include_str!("../fixtures/login-expiry/claude-login-expired-reconstructed.esc");
const FAKE: &str = include_str!("../fixtures/login-expiry/fake-claude.pl");
const DONE: &str = "✻ Fake · done (0s)";
const SPINNER: &str = "✳ Thinking… (3s · esc to interrupt)";
const ECHO: &str = "❯ Test recovery turn";
/// The open composer's prompt as the frames draw it.
const OPEN: &str = "❯\u{a0}\x1b[7m ";
/// A human's drafts in it, the client's own hint typed by hand among them.
const DRAFTS: [&str; 2] = ["❯ typed draft", "❯ Once fixed, resend your message"];
const BOUND: Duration = Duration::from_secs(15);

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

fn append(rig: &Rig, at: i64, action: &str, reference: &str, summary: &str) {
    let reference = if reference.is_empty() {
        String::new()
    } else {
        format!(",\"ref\":\"{reference}\"")
    };
    ae::store::open(&rig.dir)
        .append_event(&format!(
            "{{\"ts\":\"{}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"{SEAT}\",\"target_slot\":\"{SLOT}\",\"target_session\":\"{}\"{reference},\"summary\":\"{summary}\"}}\n",
            Timestamp::from_epoch(at),
            rig.session
        ))
        .expect("private journal");
}

fn events(rig: &Rig) -> Vec<Event> {
    rig.complete_events()
        .lines()
        .map(|line| Event::parse_line(line).expect("valid event"))
        .collect()
}

fn of(rig: &Rig, action: &str) -> Vec<Event> {
    events(rig)
        .into_iter()
        .filter(|event| event.action == action)
        .collect()
}

fn chats(rig: &Rig) -> usize {
    of(rig, "chat")
        .iter()
        .filter(|event| {
            event.actor == "watchdog"
                && event
                    .reference
                    .as_deref()
                    .is_some_and(|key| key.starts_with("login:"))
        })
        .count()
}

/// The private environment every harness and every ae child of the rig runs in.
fn shell(rig: &Rig) -> String {
    format!(
        "env -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME={} AE_HOME={} CONFIG_FILE={} /bin/sh",
        rig.scratch.display(),
        rig.scratch.display(),
        rig.scratch.join("config").display()
    )
}

// ---- the automatic move against an onset ------------------------------------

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

/// The episode and the open attempt the trigger leaves a leg, by `kind`.
fn attempt(rig: &Rig, kind: &str) -> Timestamp {
    let key = Timestamp::from_epoch(Timestamp::now().epoch() - 60);
    if kind == "return" {
        let old = key.epoch() - 600;
        let first = Timestamp::from_epoch(old).to_string();
        let cause = "headroom 98% weekly_all 7d";
        append(rig, old, "auto-reseat-headroom", "", cause);
        let quoted = format!("from fake-claude-b to fake-claude-a ({cause})");
        append(rig, old + 1, ATTEMPT_ACTION, &first, &quoted);
        append(
            rig,
            old + 2,
            "reseat",
            "",
            "reseated scout (pane %1, slot spawned.0) to fake-claude-a, seed submitted [from fake-claude-b to fake-claude-a, prior none]",
        );
        let done = format!("to fake-claude-a, seeded ({cause})");
        append(rig, old + 3, DONE_ACTION, "fake-claude-b", &done);
        let back = "return to fake-claude-b: 10% weekly_all 7d";
        append(rig, key.epoch(), "auto-reseat-return", "", back);
    } else {
        append(rig, key.epoch(), "limit", "", "");
    }
    let now = Timestamp::now().epoch();
    append(rig, now, ATTEMPT_ACTION, &key.to_string(), "");
    key
}

/// What happens while a leg stands at its gate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gap {
    Quiet,
    Onset,
    /// The journal can no longer be read.
    Unreadable,
}

fn readable(rig: &Rig, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        rig.dir.join("events.jsonl"),
        fs::Permissions::from_mode(mode),
    )
    .expect("the private journal's mode");
}

/// The real leg of the attempt keyed `key`, behind the rig's read gate.
fn leg(rig: &Rig, key: Timestamp) -> super::cli::Runner {
    let mut leg = super::cli::ae();
    leg.env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_TEST_APP_READ_GATE", rig.scratch.join("read-gate"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("AE_SENDER_OVERRIDE")
        .arg("_auto-reseat")
        .arg(&rig.dir)
        .args([SLOT, &key.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    leg
}

/// The source and destination pair every leg of this rig moves between.
fn paired(rig: &Rig, used: [u8; 2]) {
    let config = rig.scratch.join("config");
    let body = read(&config);
    fs::write(
        &config,
        format!("{body}auto_reseat = all\nauto_reseat_grace_secs = 0\nauto_reseat_at = 95\n[auto_reseat]\nfake-claude-a = fake-claude-b\n"),
    )
    .expect("private source and destination pair");
    for (home, used) in ["home-a", "home-b"].into_iter().zip(used) {
        sample_quota(rig, home, used);
    }
}

/// One real leg, held at its gate between its early read and the lifecycle
/// lock.
#[allow(
    clippy::too_many_lines,
    reason = "one scenario, kept in the order it runs"
)]
fn leg_in_the_gap(tag: &str, kind: &str, running: bool, gap: Gap) {
    let rig = Rig::new(tag);
    paired(&rig, [20, 10]);
    let pane = rig.new_pane_running(SLOT, SEAT, &shell(&rig));
    rig.seat_rows(SLOT, SEAT, "claude-a", "claude");
    if running {
        rig.start(&pane, SLOT, "claude");
        until("a live source", || rig.tool_pid(&pane, "claude").is_some());
    }
    let source = rig.tool_pid(&pane, "claude");
    assert_eq!(source.is_some(), running);
    let key = attempt(&rig, kind);
    let gate = rig.scratch.join("read-gate");
    fs::create_dir_all(&gate).expect("private barrier");
    fs::write(gate.join("@auto-reseat-pair"), "").expect("arm the read gate");
    let mut leg = leg(&rig, key);
    let mut child = leg.spawn().expect("real leg child");
    let trace = gate.join("trace");
    until("the leg at its gate", || {
        assert!(
            child.try_wait().expect("leg status").is_none(),
            "{kind}: the leg ended before its gate: {}",
            rig.events()
        );
        read(&trace).contains("held @auto-reseat-pair")
    });
    let now = Timestamp::now().epoch();
    if gap == Gap::Onset {
        append(&rig, now, SUSPECTED, "login:race", "provisional");
    }
    let moved_before = of(&rig, DONE_ACTION).len();
    if gap == Gap::Unreadable {
        readable(&rig, 0o200);
    }
    fs::remove_file(gate.join("@auto-reseat-pair")).expect("release the leg");
    let out = child.wait_with_output().expect("leg ending");
    readable(&rig, 0o600);
    let said = format!(
        "{kind} running={running}: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        rig.events()
    );
    let held = of(&rig, HELD_ACTION);
    if gap == Gap::Unreadable {
        assert!(held.iter().all(|event| {
            event
                .summary
                .as_deref()
                .is_none_or(|text| !text.contains("login-suspected"))
        }));
        assert_eq!(of(&rig, DONE_ACTION).len(), moved_before, "{said}");
        assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a", "{said}");
        assert_eq!(rig.tool_pid(&pane, "claude"), source, "{said}");
        return;
    }
    if gap == Gap::Quiet {
        assert!(
            held.iter().all(|event| event
                .summary
                .as_deref()
                .is_none_or(|text| !text.contains("login"))),
            "{said}"
        );
        if !running {
            assert_eq!(of(&rig, DONE_ACTION).len(), moved_before + 1, "{said}");
            assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-b", "{said}");
        }
        return;
    }
    assert_eq!(held.len(), 1, "{said}");
    assert!(
        held[0]
            .summary
            .as_deref()
            .is_some_and(|text| text.starts_with("login-suspected: held: ")),
        "{said}"
    );
    assert_eq!(of(&rig, DONE_ACTION).len(), moved_before, "{said}");
    assert!(of(&rig, "auto-reseat-notice").is_empty(), "{said}");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a", "{said}");
    assert_eq!(rig.tool_pid(&pane, "claude"), source, "{said}");
    let all = events(&rig);
    let found = if kind == "return" {
        ae::autoreseat::return_episode(&all, &rig.session, SLOT, SEAT)
    } else {
        ae::autoreseat::episode(&all, &rig.session, SLOT, SEAT)
    }
    .expect("the episode stays");
    assert_eq!(
        (found.attempts, found.open, found.terminal),
        (0, None, None),
        "the attempt is given back: {said}"
    );
}

#[test]
fn an_onset_before_the_lifecycle_lock_stops_the_move_that_was_already_chosen() {
    leg_in_the_gap("lrlim", "limit", true, Gap::Onset);
    leg_in_the_gap("lrret", "return", true, Gap::Onset);
}

#[test]
fn an_onset_stops_a_move_that_has_no_tool_to_stop() {
    leg_in_the_gap("lrnone", "limit", false, Gap::Onset);
    leg_in_the_gap("lrnocl", "limit", false, Gap::Quiet);
}

#[test]
fn a_standing_login_names_the_hold_of_a_return_whose_origin_is_gone() {
    for (tag, login) in [("lrgone", false), ("lrgonel", true)] {
        let rig = Rig::new(tag);
        paired(&rig, [20, 99]);
        rig.new_pane_running(SLOT, SEAT, &shell(&rig));
        rig.seat_rows(SLOT, SEAT, "claude-a", "claude");
        let key = attempt(&rig, "return");
        if login {
            let now = Timestamp::now().epoch();
            append(&rig, now, SUSPECTED, "login:gone", "provisional");
        }
        let out = leg(&rig, key).output().expect("the leg ends");
        let said = format!(
            "login={login}: {}\n{}",
            String::from_utf8_lossy(&out.stderr),
            rig.events()
        );
        let held = of(&rig, HELD_ACTION);
        assert_eq!(held.len(), 1, "{said}");
        let class = if login {
            "login-suspected: held: "
        } else {
            "other: held: the origin account no longer proves room"
        };
        assert!(
            held[0]
                .summary
                .as_deref()
                .is_some_and(|text| text.starts_with(class)),
            "{said}"
        );
        // The leg tells no hold of its own while a login episode stands.
        let told = events(&rig)
            .iter()
            .filter(|event| event.actor == "watchdog" && event.action == "chat")
            .count();
        assert_eq!(told, usize::from(!login), "{said}");
        assert!(
            !login || of(&rig, "auto-reseat-notice").is_empty(),
            "{said}"
        );
        assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a", "{said}");
    }
}

#[test]
fn a_journal_that_cannot_be_read_holds_the_move_and_names_no_login() {
    leg_in_the_gap("lrblind", "limit", true, Gap::Unreadable);

    let rig = Rig::new("lrtrig");
    let config = rig.scratch.join("config");
    let body = read(&config);
    fs::write(
        &config,
        format!("{body}auto_reseat = all\nauto_reseat_grace_secs = 0\n[auto_reseat]\nfake-claude = fake-opencode\n"),
    )
    .expect("private pair");
    let pane = rig.seat(SLOT, SEAT, "claude");
    rig.mark_limited(&pane);
    let key = Timestamp::now().epoch() - 60;
    append(&rig, key, "limit", "", "");
    let trigger = || {
        let at = format!("@{}", rig.session);
        let out = super::cli::ae()
            .args([at.as_str(), "send", SEAT, "auto reseat"])
            .env("HOME", &rig.scratch)
            .env("AE_HOME", &rig.scratch)
            .env("CONFIG_FILE", &config)
            .env("AE_SENDER_OVERRIDE", "watchdog")
            .env("_AE_EVENT_ACTION", ATTEMPT_ACTION)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .expect("the ae binary runs");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    readable(&rig, 0o200);
    let err = trigger();
    readable(&rig, 0o600);
    assert!(err.contains("declined: the journal is unreadable"), "{err}");
    append(&rig, key + 1, SUSPECTED, "login:due", "provisional");
    let err = trigger();
    assert!(err.contains("not due (Hold(Login))"), "{err}");
    assert!(of(&rig, ATTEMPT_ACTION).is_empty(), "{}", rig.events());
}

// ---- the watchdog against the lifecycle lock --------------------------------

struct Watched {
    rig: Rig,
    pane: String,
    child: Option<OwnedChild>,
}

impl Watched {
    fn new(tag: &str, frame: &str) -> Self {
        let rig = Rig::new(tag);
        let config = rig.scratch.join("config");
        let body = read(&config).replace("[workspace]\n", "[workspace]\nquota = off\n");
        fs::write(config, body).expect("private quota-off config");
        fs::write(
            rig.scratch.join("claude.pl"),
            FAKE.replace("__RIG__", &rig.scratch.to_string_lossy()),
        )
        .expect("the private fake harness");
        fs::write(rig.scratch.join("frame"), frame).expect("first frame");
        let pane = rig.new_pane_running(SLOT, SEAT, &shell(&rig));
        rig.seat_rows(SLOT, SEAT, "claude-a", "claude");
        let meta = format!(
            "{}session_id={UUID}\nlaunch_id.{SLOT}={LAUNCH}\nlaunch_time.{SLOT}={}\n",
            rig.meta(),
            Timestamp::now().epoch()
        );
        fs::write(rig.dir.join("meta"), meta).expect("a provable session and launch");
        assert!(
            rig.tmux(&["set-option", "-t", &rig.session, "@ae_session_uuid", UUID])
                .0
        );
        let mut seat = Self {
            rig,
            pane,
            child: None,
        };
        seat.start();
        seat.drawn(frame);
        fs::create_dir_all(seat.rig.scratch.join("read-gate")).expect("private barrier");
        seat.child = Some(seat.daemon());
        seat
    }

    fn start(&self) {
        self.rig.start(&self.pane, SLOT, "claude");
        until("a live tool", || {
            self.rig.tool_pid(&self.pane, "claude").is_some()
        });
    }

    fn restart(&self) {
        self.rig.kill_tools(&self.pane);
        self.start();
    }

    fn daemon(&self) -> OwnedChild {
        super::cli::ae()
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&self.rig.dir)
            .args(["--interval", "1", "--step-channel", "login-race"])
            .args(["--idle-nudge-secs", "0", "--stale-secs", "3600"])
            .args(["--tg-supervise-secs", "0"])
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.scratch)
            .env("CONFIG_FILE", self.rig.scratch.join("config"))
            .env("AE_TEST_APP_READ_GATE", self.rig.scratch.join("read-gate"))
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(Stdio::null())
            .stderr(fs::File::create(self.rig.scratch.join("watchdog-err")).expect("a log"))
            .spawn()
            .expect("the real stepped watchdog")
    }

    fn stepper(&self) -> Stepper {
        let mut steps = Stepper::new(&self.rig.sock, "login-race");
        steps.ready();
        steps
    }

    fn drawn(&self, frame: &str) {
        until("the frame in the pane", || {
            read(self.rig.scratch.join("drawn-frame")) == frame
        });
        // The fake names a frame drawn before tmux has painted it: only these
        // rows, and no row of the last frame, are this one on the screen.
        let drawn = format!("login-fixture-ready\n{}", visible(frame));
        until("this frame alone on tmux's screen", || {
            rows(&self.rig.capture(&self.pane)).eq(rows(&drawn))
        });
        assert!(self.rig.tmux(&["clear-history", "-t", &self.pane]).0);
    }

    fn draw(&self, frame: &str) {
        let path = self.rig.scratch.join("frame");
        let next = path.with_extension("next");
        fs::write(&next, frame).expect("prepare the frame");
        fs::rename(next, path).expect("publish the frame");
        self.drawn(frame);
    }

    /// The session's lifecycle lock, as a move holds it.
    fn lock(&self) -> fs::File {
        let path = self
            .rig
            .dir
            .parent()
            .expect("a sessions directory")
            .join(format!(".lifecycle.{}.lock", self.rig.session));
        ae::store::lock(&path, BOUND).expect("the lifecycle lock")
    }

    fn counts(&self, suspected: usize, released: usize, told: usize) {
        let found = (
            of(&self.rig, SUSPECTED).len(),
            of(&self.rig, RELEASED).len(),
            chats(&self.rig),
        );
        assert_eq!(
            found,
            (suspected, released, told),
            "{}\n{}",
            self.rig.events(),
            read(self.rig.scratch.join("watchdog-err"))
        );
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.rig.dir.join("meta"));
        let _ = self.rig.tmux(&["wait-for", "-S", "login-race"]);
        let deadline = Instant::now() + BOUND;
        if let Some(child) = self.child.as_mut() {
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// The text of `frame` as a terminal shows it.
fn visible(frame: &str) -> String {
    let mut rows = Vec::new();
    for segment in ae::sgr::parse(frame) {
        rows.resize_with(rows.len().max(segment.line + 1), String::new);
        rows[segment.line].push_str(&segment.text);
    }
    rows.join("\n")
}

/// The rows of `screen` that hold anything.
fn rows(screen: &str) -> impl Iterator<Item = &str> {
    screen
        .lines()
        .map(str::trim_end)
        .filter(|row| !row.is_empty())
}

fn frame(rows: &[&str]) -> String {
    let (_, rest) = FRAME.split_once('\n').expect("first transcript row");
    format!("{}\n{rest}", rows.join("\n"))
}

#[test]
fn a_held_lifecycle_lock_books_nothing_and_loses_nothing() {
    let seat = Watched::new("lrlock", FRAME);
    let mut steps = seat.stepper();
    let held = seat.lock();
    steps.steps(3);
    seat.counts(0, 0, 0);
    drop(held);
    steps.step();
    seat.counts(1, 0, 1);

    // A release waits for the lock the same way.
    let held = seat.lock();
    seat.draw(&frame(&[ECHO, SPINNER]));
    steps.step();
    seat.draw(&frame(&[ECHO, DONE]));
    steps.steps(2);
    seat.counts(1, 0, 1);
    drop(held);
    steps.step();
    seat.counts(1, 1, 1);

    // A new pair opens a new episode of its own.
    seat.draw(FRAME);
    steps.steps(2);
    seat.counts(2, 1, 2);
    let keys: Vec<_> = of(&seat.rig, SUSPECTED)
        .into_iter()
        .map(|event| event.reference)
        .collect();
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn one_sight_after_healthy_cycles_is_no_onset() {
    let seat = Watched::new("lrsight", &frame(&[DONE]));
    let mut steps = seat.stepper();
    seat.draw(FRAME);
    steps.step();
    seat.counts(0, 0, 0);
    // After one healthy cycle more, so no sight pairs with any of them.
    seat.draw(&frame(&[DONE]));
    steps.steps(2);
    seat.draw(FRAME);
    steps.step();
    seat.counts(0, 0, 0);
    steps.step();
    seat.counts(1, 0, 1);
}

/// A commit the cycle has already judged, held before its lock while `between`
/// changes the world, then let go.
fn interrupted(seat: &Watched, steps: &mut Stepper, between: impl FnOnce()) {
    let gate = seat.rig.scratch.join("read-gate");
    let key = gate.join("@login-commit");
    let held = || read(gate.join("trace")).lines().count();
    let before = held();
    fs::write(&key, "").expect("arm the commit gate");
    std::thread::scope(|scope| {
        let run = scope.spawn(|| steps.step());
        until("the commit at its gate", || held() > before);
        between();
        fs::remove_file(&key).expect("let the commit go");
        run.join().expect("the stepped cycle");
    });
}

#[test]
fn a_commit_gate_alone_changes_nothing() {
    let seat = Watched::new("lrctl", FRAME);
    let mut steps = seat.stepper();
    interrupted(&seat, &mut steps, || {});
    seat.counts(1, 0, 1);
    seat.draw(&frame(&[ECHO, SPINNER]));
    steps.step();
    seat.draw(&frame(&[ECHO, DONE]));
    interrupted(&seat, &mut steps, || {});
    seat.counts(1, 1, 1);
}

#[test]
fn an_onset_is_not_written_for_a_start_that_ended_after_its_read() {
    let seat = Watched::new("lrstop", FRAME);
    let mut steps = seat.stepper();
    // A move that stopped the tool and published nothing.
    interrupted(&seat, &mut steps, || seat.rig.kill_tools(&seat.pane));
    seat.counts(0, 0, 0);
    // Another start of the same seat, drawing the same row.
    seat.start();
    seat.drawn(FRAME);
    steps.step();
    interrupted(&seat, &mut steps, || seat.restart());
    seat.counts(0, 0, 0);
    // Another launch published over a process that still stands in the table.
    let old = seat.rig.tool_pid(&seat.pane, "claude");
    seat.drawn(FRAME);
    steps.step();
    interrupted(&seat, &mut steps, || {
        let launch = seat.rig.meta_row(&format!("launch_id.{SLOT}"));
        assert!(!launch.is_empty());
        let meta = seat
            .rig
            .meta()
            .replace(&launch, "33333333-3333-4333-8333-333333333333");
        fs::write(seat.rig.dir.join("meta"), meta).expect("publish another launch");
    });
    seat.counts(0, 0, 0);
    assert_eq!(seat.rig.tool_pid(&seat.pane, "claude"), old);
}

#[test]
fn a_recovery_is_not_written_for_a_start_that_ended_after_its_read() {
    let seat = Watched::new("lrrec", FRAME);
    let mut steps = seat.stepper();
    steps.steps(2);
    seat.counts(1, 0, 1);
    seat.draw(&frame(&[ECHO, SPINNER]));
    steps.step();
    seat.draw(&frame(&[ECHO, DONE]));
    interrupted(&seat, &mut steps, || {
        seat.restart();
        seat.drawn(&frame(&[ECHO, DONE]));
    });
    seat.counts(1, 0, 1);
    // The running turn on one start, the finished one on another.
    steps.step();
    seat.counts(1, 0, 1);
    // The same start, whole: a start that is not the onset's may answer, once
    // its composer holds no draft.
    seat.draw(&frame(&[ECHO, SPINNER]));
    steps.step();
    for draft in DRAFTS {
        let drafted = frame(&[ECHO, DONE]).replace(OPEN, draft);
        assert_ne!(drafted, frame(&[ECHO, DONE]));
        seat.draw(&drafted);
        steps.step();
        seat.counts(1, 0, 1);
    }
    seat.draw(&frame(&[ECHO, DONE]));
    steps.step();
    seat.counts(1, 1, 1);
}

#[test]
fn a_one_frame_answer_over_a_draft_releases_nothing() {
    let seat = Watched::new("lrdraft", FRAME);
    let mut steps = seat.stepper();
    steps.steps(2);
    seat.counts(1, 0, 1);
    let row = FRAME.lines().next().expect("the login row");
    let answered = frame(&[row, ECHO, DONE]);
    for draft in DRAFTS {
        let drafted = answered.replace(OPEN, draft);
        assert_ne!(drafted, answered);
        seat.draw(&drafted);
        steps.step();
        seat.counts(1, 0, 1);
    }
    seat.draw(&answered);
    steps.step();
    seat.counts(1, 1, 1);
}

#[test]
fn a_lost_chat_row_is_repaired_once_and_only_while_its_episode_stands() {
    let seat = Watched::new("lrchat", &frame(&[DONE]));
    let mut steps = seat.stepper();
    let now = Timestamp::now().epoch();
    append(&seat.rig, now, SUSPECTED, "login:lost", "provisional");
    let held = seat.lock();
    steps.step();
    seat.counts(1, 0, 0);
    drop(held);
    // The episode ends between the cycle's read and its append.
    interrupted(&seat, &mut steps, || {
        append(&seat.rig, now, RELEASED, "login:lost", "x");
    });
    seat.counts(1, 1, 0);
    // Another episode replaces it there: the old one's row stays unwritten.
    append(&seat.rig, now, SUSPECTED, "login:old", "provisional");
    interrupted(&seat, &mut steps, || {
        append(&seat.rig, now, RELEASED, "login:old", "x");
        append(&seat.rig, now, SUSPECTED, "login:new", "provisional");
    });
    seat.counts(3, 2, 0);
    steps.steps(3);
    seat.counts(3, 2, 1);
    assert!(
        of(&seat.rig, "chat")
            .iter()
            .any(|event| event.reference.as_deref() == Some("login:new"))
    );
    // Told already, from another writer of the same key, between the two.
    append(&seat.rig, now, RELEASED, "login:new", "x");
    append(&seat.rig, now, SUSPECTED, "login:told", "provisional");
    interrupted(&seat, &mut steps, || {
        let line = format!(
            "{{\"ts\":\"{}\",\"actor\":\"watchdog\",\"action\":\"chat\",\"ref\":\"login:told\",\"summary\":\"x\"}}\n",
            Timestamp::from_epoch(now)
        );
        ae::store::open(&seat.rig.dir)
            .append_event(&line)
            .expect("private journal");
    });
    seat.counts(4, 3, 2);
}
