//! Frozen P3b acceptance, authored before implementation by p3b-nav.
//! Real private tmux and real daemon. Quota-off trace lines count iterations;
//! publication checks independently prove done follows the cycle's effects.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures inspect their private filesystem and tmux processes"
)]

use std::fs;
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use super::cli::OwnedChild;
use super::seat_relaunch::Rig;
use super::watchdog_step::Stepper;

const BOUND: Duration = Duration::from_secs(10);

fn words(values: &[&str]) -> Vec<String> {
    values.iter().map(|word| (*word).to_owned()).collect()
}

fn fixture(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    let path = rig.scratch.join("config");
    let config = fs::read_to_string(&path).expect("fixture config");
    fs::write(path, format!("{config}quota = off\n"))
        .expect("disable all vendor quota reads, retain cadence receipts");
    rig
}

fn receipts(rig: &Rig) -> usize {
    let text = fs::read_to_string(rig.scratch.join("step-trace")).unwrap_or_default();
    assert!(text.lines().all(|line| line == "skipped"), "{text}");
    text.lines().count()
}

fn signal(rig: &Rig, channel: &str) {
    assert!(rig.tmux(&["wait-for", "-S", channel]).0, "signal {channel}");
}

fn exited(child: &mut Child, context: &str) -> ExitStatus {
    let deadline = Instant::now() + BOUND;
    loop {
        if let Some(status) = child.try_wait().expect("read child exit") {
            return status;
        }
        assert!(Instant::now() < deadline, "{context}: child did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct Daemon<'a> {
    rig: &'a Rig,
    channel: String,
    child: OwnedChild,
    stopped: bool,
}

impl<'a> Daemon<'a> {
    fn start(rig: &'a Rig, channel: &str) -> Self {
        Self::start_at(rig, channel, &rig.scratch)
    }

    fn start_at(rig: &'a Rig, channel: &str, home: &Path) -> Self {
        fs::write(rig.scratch.join("step-trace"), "").expect("fresh receipt file");
        let child = super::cli::ae()
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&rig.dir)
            .args([
                "--interval",
                "1",
                "--step-channel",
                channel,
                "--quota-every-secs",
                "1",
                "--idle-nudge-secs",
                "0",
                "--tg-supervise-secs",
                "0",
            ])
            .env("HOME", home)
            .env("AE_HOME", &rig.scratch)
            .env("CONFIG_FILE", rig.scratch.join("config"))
            .env("AE_TEST_QUOTA_TRACE", rig.scratch.join("step-trace"))
            .env("AE_TEST_APP_READ_GATE", rig.scratch.join("read-gate"))
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(Stdio::null())
            .stderr(fs::File::create(rig.scratch.join("step-err")).expect("daemon log"))
            .spawn()
            .expect("real stepped watchdog");
        Self {
            rig,
            channel: channel.to_owned(),
            child,
            stopped: false,
        }
    }

    fn stop(&mut self) -> ExitStatus {
        let meta = self.rig.dir.join("meta");
        let saved = fs::read(&meta).expect("save meta before stopping");
        fs::remove_file(&meta).expect("request ordinary daemon stop");
        signal(self.rig, &self.channel);
        let status = exited(&mut self.child, "meta-delete stop");
        self.stopped = true;
        fs::write(meta, saved).expect("restore fixture meta");
        status
    }
}

impl Drop for Daemon<'_> {
    fn drop(&mut self) {
        // On assertion failure too: release the daemon's waiter before the
        // owned child can kill the daemon and before Rig kills the server.
        if !self.stopped {
            let _ = fs::remove_file(self.rig.dir.join("meta"));
            let _ = self.rig.tmux(&["wait-for", "-S", &self.channel]);
            let deadline = Instant::now() + BOUND;
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Independent, bounded observer. Its timeout cleanup RELEASES and reaps the
/// wait-for client. `cli::tmux_signalled` kills timed-out waiters and is unsuitable.
struct DoneWait<'a> {
    rig: &'a Rig,
    channel: String,
    child: OwnedChild,
    reaped: bool,
}

impl<'a> DoneWait<'a> {
    fn new(rig: &'a Rig, channel: &str) -> Self {
        let child = super::cli::tmux_waiter(&rig.sock, channel).expect("private channel observer");
        Self {
            rig,
            channel: channel.to_owned(),
            child,
            reaped: false,
        }
    }

    fn signalled(&mut self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().expect("channel observer exit") {
                self.reaped = true;
                assert!(status.success(), "a signal releases normally: {status}");
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for DoneWait<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            signal(self.rig, &self.channel);
            let status = exited(&mut self.child, "released channel observer");
            assert!(status.success(), "released, never killed: {status}");
        }
    }
}

#[test]
fn hidden_step_channel_accepts_safe_names_among_numeric_knobs() {
    for channel in ["p3b", "P3b_7-safe"] {
        let request = ae::cli::Request::parse(&words(&[
            ae::cli::WATCHDOG_RUN,
            "/unused",
            "--interval",
            "7",
            "--step-channel",
            channel,
            "--quota-every-secs",
            "1",
        ]));
        assert!(
            matches!(request, ae::cli::Request::WatchdogRun { .. }),
            "the hidden daemon accepts the test knob: {request:?}"
        );
    }
}

#[test]
fn hidden_step_channel_refuses_empty_unsafe_and_missing_names() {
    for channel in ["", "has space", "semi;colon", "line\nbreak", "slash/name"] {
        let request = ae::cli::Request::parse(&words(&[
            ae::cli::WATCHDOG_RUN,
            "/unused",
            "--step-channel",
            channel,
        ]));
        assert!(matches!(request, ae::cli::Request::UsageError(_)));
    }
    assert!(matches!(
        ae::cli::Request::parse(&words(&[
            ae::cli::WATCHDOG_RUN,
            "/unused",
            "--step-channel"
        ])),
        ae::cli::Request::UsageError(_)
    ));
}

#[test]
fn public_lifecycle_verbs_refuse_step_channel_before_any_mutation() {
    let rig = fixture("steppublic");
    let meta = fs::read(rig.dir.join("meta")).expect("meta snapshot");
    let journal = rig.events();
    for verb in ["watchdog", "loop"] {
        let (code, _, error) = rig.run_top(
            &rig.main_pane,
            &[
                verb,
                "start",
                &rig.session,
                "--",
                "--step-channel",
                "forbidden",
            ],
        );
        assert_eq!(code, Some(2), "{verb}: {error}");
        assert!(error.contains("Usage:"), "a named usage refusal: {error}");
        assert_eq!(fs::read(rig.dir.join("meta")).expect("meta"), meta);
        assert_eq!(rig.events(), journal, "no lifecycle audit was booked");
        assert!(!rig.dir.join(".watchdog.pid").exists());
    }
}

#[test]
fn ready_and_steps_count_exactly_n_completed_cycles_with_effects_before_done() {
    let rig = fixture("stepcount");
    let mut daemon = Daemon::start(&rig, "p3b-count-1");
    let mut stepper = Stepper::new(&rig.sock, "p3b-count-1");
    stepper.ready();
    assert_eq!(
        receipts(&rig),
        1,
        "ready acknowledges the eager startup cycle"
    );
    assert_eq!(
        stepper.cycles(),
        0,
        "ready is the origin, not a requested step"
    );
    stepper.steps(0);
    assert_eq!(receipts(&rig), 1, "zero requested cycles means no work");
    for expected in 1..=3 {
        assert!(
            rig.tmux(&[
                "set-option",
                "-w",
                "-t",
                &rig.main_pane,
                ae::theme::WINDOW_AGENTS_OPTION,
                "p3b-unpublished",
            ])
            .0
        );
        stepper.step();
        assert_eq!(receipts(&rig), expected + 1, "one pass per requested cycle");
        let (ok, published) = rig.tmux(&[
            "show-options",
            "-wqv",
            "-t",
            &rig.main_pane,
            ae::theme::WINDOW_AGENTS_OPTION,
        ]);
        assert!(
            ok && published.contains("lead"),
            "done follows publication: {published}"
        );
        assert!(!published.contains("p3b-unpublished"));
        assert_eq!(stepper.cycles(), expected as u64);
    }
    stepper.steps(3);
    assert_eq!(receipts(&rig), 7);
    assert_eq!(stepper.cycles(), 6);
    assert!(daemon.stop().success());
}

/// A deliberate real interval crossing proves the daemon cannot free-run.
#[test]
fn elapsed_time_attach_and_an_unrelated_channel_do_not_start_a_stepped_cycle() {
    let rig = fixture("stepquiet");
    let mut daemon = Daemon::start(&rig, "p3b-quiet-1");
    let mut stepper = Stepper::new(&rig.sock, "p3b-quiet-1");
    stepper.ready();
    let _attached = super::cli::tmux_attached_client(&rig.sock, &rig.session)
        .expect("real attached control client");
    let deadline = Instant::now() + BOUND;
    while !rig
        .tmux(&["list-clients", "-F", "#{client_session}"])
        .1
        .lines()
        .any(|session| session == rig.session)
    {
        assert!(
            Instant::now() < deadline,
            "the control client really attached"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    signal(&rig, "p3b-unrelated");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        receipts(&rig),
        1,
        "neither real interval, attachment nor other channel is a step"
    );
    let mut extra = DoneWait::new(&rig, "p3b-quiet-1-done");
    assert!(
        !extra.signalled(Duration::from_millis(100)),
        "no duplicate done"
    );
    drop(extra);
    stepper.step();
    assert_eq!(receipts(&rig), 2, "the actual step is the positive control");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        receipts(&rig),
        2,
        "an expired step deadline must not stay latched after the first step"
    );
    assert!(daemon.stop().success());
}

#[test]
fn step_until_checks_before_stepping_and_returns_only_the_cycles_it_used() {
    let rig = fixture("stepuntil");
    let mut daemon = Daemon::start(&rig, "p3b-until-1");
    let mut stepper = Stepper::new(&rig.sock, "p3b-until-1");
    stepper.ready();
    assert_eq!(stepper.step_until(|| true), Some(0));
    assert_eq!(receipts(&rig), 1);
    assert_eq!(stepper.step_until(|| receipts(&rig) >= 4), Some(3));
    assert_eq!(receipts(&rig), 4);
    assert_eq!(stepper.cycles(), 3);
    assert!(daemon.stop().success());
}

#[test]
fn meta_delete_stops_without_a_false_cycle_done_acknowledgement() {
    let rig = fixture("stepstop");
    let mut daemon = Daemon::start(&rig, "p3b-stop-1");
    let mut stepper = Stepper::new(&rig.sock, "p3b-stop-1");
    stepper.ready();
    let mut terminal_done = DoneWait::new(&rig, "p3b-stop-1-done");
    assert!(daemon.stop().success());
    assert_eq!(receipts(&rig), 1, "stopping is not another completed cycle");
    assert!(!terminal_done.signalled(Duration::from_millis(200)));
    assert!(!rig.dir.join(".watchdog.pid").exists());
}

/// One requested iteration of a daemon that must outlive it.
fn acknowledged(daemon: &mut Daemon<'_>, context: &str) {
    let mut done = DoneWait::new(daemon.rig, &format!("{}-done", daemon.channel));
    signal(daemon.rig, &daemon.channel);
    let deadline = Instant::now() + 6 * BOUND;
    while !done.signalled(Duration::from_millis(50)) {
        let ended = daemon.child.try_wait().expect("read the daemon");
        assert_eq!(ended, None, "{context}: the daemon ended");
        assert!(Instant::now() < deadline, "{context}: no acknowledgement");
    }
}

/// Inside a move the name is absent while the mover still holds the sessions
/// directory. That is no departure: the same daemon retries, and only the
/// directory it first pinned gets another cycle.
#[test]
fn a_step_inside_a_held_move_retries_and_only_the_original_session_resumes() {
    let rig = fixture("stepmove");
    let mut daemon = Daemon::start(&rig, "p3b-move-1");
    // Keep the stepper until the daemon exits. Drop sends a cleanup step.
    let mut stepper = Stepper::new(&rig.sock, "p3b-move-1");
    stepper.ready();
    let sessions = rig.dir.parent().expect("the sessions directory");
    let parked = sessions.join("parked");
    for (original, cycles) in [(true, 1), (false, 2)] {
        let mover = fs::File::open(sessions).expect("the sessions directory");
        let deadline = Instant::now() + BOUND;
        while mover.try_lock().is_err() {
            assert!(Instant::now() < deadline, "the mover never enters");
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::rename(&rig.dir, &parked).expect("the move leaves the name empty");
        acknowledged(&mut daemon, "inside the move");
        assert_eq!(receipts(&rig), cycles, "a retry only");
        if original {
            fs::rename(&parked, &rig.dir).expect("the original returns");
            drop(mover);
            acknowledged(&mut daemon, "after the move");
            assert_eq!(receipts(&rig), 2, "the same daemon resumes");
        }
    }
    fs::create_dir(&rig.dir).expect("a replacement directory");
    fs::copy(parked.join("meta"), rig.dir.join("meta")).expect("the same record");
    signal(&rig, "p3b-move-1");
    assert!(exited(&mut daemon.child, "a replacement").success());
    daemon.stopped = true;
    assert_eq!(receipts(&rig), 2, "a replacement gets no cycle");
}

fn server_fds(rig: &Rig) -> usize {
    let (ok, pid) = rig.tmux(&["display-message", "-p", "#{pid}"]);
    assert!(ok);
    let pid = pid.trim().parse::<u32>().expect("real tmux server pid");
    super::cli::descriptor_count(pid)
}

#[test]
fn server_fd_detector_observes_and_releases_a_real_wait_client() {
    let rig = fixture("stepfddetector");
    let before = server_fds(&rig);
    assert!(before > 0, "the fd detector must see the actual server");
    // Calibration: this real, pending waiter must change the detector.
    let mut calibration = DoneWait::new(&rig, "p3b-fd-calibration");
    let deadline = Instant::now() + BOUND;
    while server_fds(&rig) <= before {
        assert!(
            Instant::now() < deadline,
            "detector did not see the live wait client"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!calibration.signalled(Duration::from_millis(20)));
    drop(calibration); // Releases a timed-out observer, never kills it.
    assert!(server_fds(&rig) <= before + 1);
}

/// Eight independent real daemon starts and 24 cycles exercise channel reuse
/// cleanup. Any runtime above ten seconds is process and tmux work, not a sleep.
#[test]
fn fresh_channel_restarts_leave_no_server_fd_growth() {
    let rig = fixture("stepfds");
    let before = server_fds(&rig);
    assert!(before > 0);
    for start in 0..8 {
        let channel = format!("p3b-fd-{start}");
        let mut daemon = Daemon::start(&rig, &channel);
        let mut stepper = Stepper::new(&rig.sock, &channel);
        stepper.ready();
        stepper.steps(2);
        assert_eq!(receipts(&rig), 3, "fresh channel means no prior-start work");
        assert!(daemon.stop().success());
        drop(stepper);
        assert!(
            server_fds(&rig) <= before + 1,
            "start {start}: a normally released wait client must not accumulate server fds"
        );
    }
}

#[test]
fn stepper_ready_timeout_releases_and_reaps_its_own_wait_client() {
    let rig = fixture("steptimeout");
    let before = server_fds(&rig);
    assert!(before > 0);
    for attempt in 0..8 {
        let channel = format!("p3b-timeout-{attempt}");
        let mut stepper = Stepper::with_timeout(&rig.sock, &channel, Duration::from_millis(100));
        let started = Instant::now();
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stepper.ready()));
        let payload = failure.expect_err("no daemon means no completion acknowledgement");
        let text = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .expect("timeout diagnostic is text");
        assert!(text.contains(&channel), "timeout names its channel: {text}");
        assert!(text.contains('0'), "timeout names its cycle count: {text}");
        assert!(
            started.elapsed() < BOUND,
            "short bound reaches its red promptly"
        );
        drop(stepper);
        assert!(
            server_fds(&rig) <= before + 1,
            "attempt {attempt}: a timed-out Stepper must release its actual done waiter"
        );
    }
}

#[test]
fn server_rebind_stops_the_step_transport_without_a_false_done() {
    let rig = fixture("steprebind");
    let other = fixture("stepother");
    let mut daemon = Daemon::start(&rig, "p3b-rebind-1");
    let mut stepper = Stepper::new(&rig.sock, "p3b-rebind-1");
    stepper.ready();
    let meta = rig.dir.join("meta");
    let old = fs::read_to_string(&meta).expect("fixture meta");
    let rebound = old.replace(
        &format!("tmux_server={}\n", rig.sock.display()),
        &format!("tmux_server={}\n", other.sock.display()),
    );
    assert_ne!(rebound, old, "the server selector actually changed");
    fs::write(&meta, rebound).expect("rebind fixture server");
    let mut done = DoneWait::new(&rig, "p3b-rebind-1-done");
    signal(&rig, "p3b-rebind-1");
    let status = exited(&mut daemon.child, "step-mode rebind refusal");
    daemon.stopped = true;
    assert_eq!(status.code(), Some(1));
    assert!(
        fs::read_to_string(rig.scratch.join("step-err"))
            .expect("daemon log")
            .contains("rebind")
    );
    assert!(!done.signalled(Duration::from_millis(200)));
    assert_eq!(receipts(&rig), 1);
    fs::write(meta, old).expect("restore fixture server");
}

// Retained real-interval anchors (the module migration must keep their complete
// bodies and required helpers byte-identical or supply a separately reviewed
// real-interval equivalent before changing them):
// start: watchdog_glue::a_starting_daemon_replaces_the_off_segment_a_stop_left_behind
// restart and stop-on-meta-delete: autotrust_spec::measured_yes_and_no_use_only_the_arrow_then_enter_once_across_watchdog_restart
// adopter: watchdog_glue::a_running_watchdog_fills_a_watchdogless_peers_fleet_strip_and_writes_nothing_else

// This import documents that all paths used by the helper contract are Path;
// the function also lets compilation validate the agreed constructor type.
const _: fn(&Path, &str) -> Stepper = Stepper::new;

// P1 dialog notice: the daemon observes real fake tool processes on its private
// socket. The fake codex screen is deliberately outside every frame grammar.
const DIALOG_SESSION: &str = "d1410a00-1111-4111-8111-111111111111";
const DIALOG_SCOUT: &str = "d1410a01-1111-4111-8111-111111111111";
const DIALOG_AGY: &str = "d1410a02-1111-4111-8111-111111111111";
const DIALOG_CLAUDE: &str = "d1410a03-1111-4111-8111-111111111111";
// sha256 of the entire nonblank visible frame, "fake agent is starting".
const DIALOG_HASH: &str = "c7264603b2c91c7091086d3191f1bbf1fb3dcd61d63fa2b042828c76ae1ad6ba";

fn dialog_rig(tag: &str) -> Rig {
    let rig = fixture(tag);
    let meta = format!(
        "{}session_id={DIALOG_SESSION}\nlaunch_id.spawned.0={DIALOG_SCOUT}\n\
         launch_id.spawned.1={DIALOG_AGY}\nlaunch_id.spawned.2={DIALOG_CLAUDE}\n",
        rig.meta()
    );
    fs::write(rig.dir.join("meta"), meta).expect("session and launch identities");
    assert!(
        rig.tmux(&[
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            DIALOG_SESSION,
        ])
        .0
    );
    rig
}

fn dialog_rows(rig: &Rig, action: &str) -> Vec<ae::events::Event> {
    rig.complete_events()
        .lines()
        .map(|line| ae::events::Event::parse_line(line).expect("complete journal row"))
        .filter(|row| row.action == action)
        .collect()
}

fn dialog_unreadable_claude(rig: &Rig) {
    // Replay the opaque startup frame with Claude so this control still
    // uses an eligible streak and the same independent frame hash.
    fs::copy(rig.scratch.join("codex.pl"), rig.scratch.join("claude.pl"))
        .expect("opaque Claude fixture frame");
}

fn dialog_role_main(rig: &Rig, tool: &str) {
    let overlay = rig.scratch.join("orchestrator.config");
    fs::write(&overlay, "[workspace]\nquota = off\n").expect("seat overlay");
    let meta = rig
        .meta()
        .replace(
            "profile.main=fake-opencode",
            &format!("profile.main=fake-{tool}"),
        )
        .replace("agent_bin.main=opencode", &format!("agent_bin.main={tool}"));
    fs::write(
        rig.dir.join("meta"),
        format!(
            "{meta}meta_agent=true\nlocal_config={}\nlaunch_id.main={DIALOG_SCOUT}\n",
            overlay.display()
        ),
    )
    .expect("proved role, not the literal session name");
}

fn dialog_owner_rows(rig: &Rig) -> Vec<ae::events::Event> {
    dialog_rows(rig, "chat")
        .into_iter()
        .filter(|row| {
            row.summary
                .as_deref()
                .is_some_and(|text| text.starts_with("dialog stuck: "))
        })
        .collect()
}

fn check_dialog_open(rig: &Rig, pane: &str, pid: u32) -> String {
    let rows = dialog_rows(rig, "dialog-stuck");
    let [row] = rows.as_slice() else {
        panic!("one open for the modelled Unknown seat: {rows:?}");
    };
    assert_eq!(row.actor, "watchdog");
    assert_eq!(row.target.as_deref(), Some("scout"));
    assert_eq!(row.target_slot.value(), Some("spawned.0"));
    assert_eq!(row.target_session.value(), Some(rig.session.as_str()));
    assert_eq!(row.target_session_id.value(), Some(DIALOG_SESSION));
    assert_eq!(row.target_pane.as_deref(), Some(pane));
    let summary = row.summary.as_deref().expect("metadata-only summary");
    for member in [
        "cause=unknown-3".to_owned(),
        format!("start=spawned.0:{DIALOG_SCOUT}:{pid}"),
        format!("frame={DIALOG_HASH}"),
        "profile=fake-claude".to_owned(),
    ] {
        assert!(
            summary.split_whitespace().any(|word| word == member),
            "{summary}"
        );
    }
    assert!(
        !summary.contains("fake agent is starting"),
        "pane words must stay out"
    );
    let episode = row.reference.as_deref().expect("minted episode");
    assert!(episode.starts_with("dg-"), "{episode}");
    episode.to_owned()
}

#[test]
fn dialoganswer_three_unknown_observations_open_one_episode_and_restart_keeps_it() {
    use ae::harness_state::{HarnessState, classify};
    use ae::tool::ToolKind;

    let rig = dialog_rig("dialogstreak");
    let agy = rig.seat("spawned.1", "blind", "agy");
    super::autoreseat::prepare_limitstop_playback(
        &rig,
        "claude",
        include_str!("../fixtures/claude-limit-menu/claude-limit-menu-39col.txt"),
    );
    let claude = rig.seat("spawned.2", "known", "claude");
    // The limit playback is already running. A separate Claude start now
    // uses the same opaque startup frame that the Codex fake supplied.
    dialog_unreadable_claude(&rig);
    let pane = rig.seat("spawned.0", "scout", "claude");
    let pid = rig.tool_pid(&pane, "claude").expect("live modelled tool");
    assert!(rig.tool_pid(&agy, "agy").is_some());
    assert!(rig.tool_pid(&claude, "claude").is_some());
    assert_eq!(rig.capture(&pane).trim(), "fake agent is starting");
    assert_eq!(
        classify(&rig.capture(&pane), ToolKind::Claude),
        HarnessState::Unknown
    );
    assert_eq!(
        classify(&rig.capture(&agy), ToolKind::Agy),
        HarnessState::Unknown
    );
    assert!(ae::watchdog::limit_menu_idle(
        &rig.capture(&claude),
        "claude"
    ));
    assert_eq!(
        classify(&rig.capture(&claude), ToolKind::Claude),
        HarnessState::Unknown
    );

    let mut daemon = Daemon::start(&rig, "dialogfirst");
    let mut stepper = Stepper::new(&rig.sock, "dialogfirst");
    stepper.ready();
    assert!(dialog_rows(&rig, "dialog-stuck").is_empty(), "one reading");
    stepper.step();
    assert!(dialog_rows(&rig, "dialog-stuck").is_empty(), "two readings");
    stepper.step();
    let episode = check_dialog_open(&rig, &pane, pid);
    stepper.steps(4);
    assert_eq!(check_dialog_open(&rig, &pane, pid), episode);
    assert!(dialog_rows(&rig, "dialog-stuck-cleared").is_empty());
    // One fact in both views, in words for a person: the id is for the orchestrator.
    // The tag makes it a running session, as a launch does.
    assert!(
        rig.tmux(&["set-environment", "-t", &rig.session, "AE_SESSION", "1"])
            .0
    );
    let words = format!("may wait at a question on its screen; look at the pane {pane}");
    for view in [&["brief", &rig.session][..], &["list", "--needs-attn"]] {
        let shown = rig.run_top(&pane, view);
        assert_eq!(shown.0, Some(0), "{shown:?}");
        let shown = shown.1.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(shown.contains(&words), "{view:?}: {shown}");
        assert!(!shown.contains(&episode), "{view:?}: {shown}");
    }
    assert!(daemon.stop().success(), "a clean daemon stop");

    let mut daemon = Daemon::start(&rig, "dialogsecond");
    let mut stepper = Stepper::new(&rig.sock, "dialogsecond");
    stepper.ready();
    stepper.steps(3);
    assert_eq!(check_dialog_open(&rig, &pane, pid), episode);
    assert!(dialog_rows(&rig, "dialog-stuck-cleared").is_empty());
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_a_new_tool_start_does_not_inherit_the_old_unknown_streak() {
    let rig = dialog_rig("dialognewstart");
    dialog_unreadable_claude(&rig);
    let pane = rig.seat("spawned.0", "scout", "claude");
    let first = rig.tool_pid(&pane, "claude").expect("first start");
    let mut daemon = Daemon::start(&rig, "dialognew");
    let mut stepper = Stepper::new(&rig.sock, "dialognew");
    stepper.ready();
    stepper.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "two old readings"
    );
    rig.kill_tools(&pane);
    stepper.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "no running tool"
    );
    rig.start(&pane, "spawned.0", "claude");
    let second = rig.tool_pid(&pane, "claude").expect("successor start");
    assert_ne!(first, second);
    stepper.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "first new reading"
    );
    stepper.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "second new reading"
    );
    stepper.step();
    check_dialog_open(&rig, &pane, second);
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_proved_role_main_notices_owner_once_and_reopens_on_new_start() {
    let rig = dialog_rig("dialogowner");
    dialog_role_main(&rig, "claude");
    dialog_unreadable_claude(&rig);
    rig.start(&rig.main_pane, "main", "claude");
    assert_eq!(rig.capture(&rig.main_pane).trim(), "fake agent is starting");
    let owner_rows = || dialog_owner_rows(&rig);
    let mut daemon = Daemon::start(&rig, "dialogowner1");
    let mut steps = Stepper::new(&rig.sock, "dialogowner1");
    steps.ready();
    steps.step();
    assert!(owner_rows().is_empty(), "two Unknown readings");
    steps.step();
    let opened = dialog_rows(&rig, "dialog-stuck");
    assert_eq!(opened.len(), 1);
    let episode = opened[0].reference.as_deref().expect("episode");
    let text = format!(
        "dialog stuck: {} lead pane {} profile fake-claude cause unknown-3 frame {DIALOG_HASH} episode {episode} — no orchestrator can answer it; inspect: ae @{} peek lead; never type in that pane",
        rig.session, rig.main_pane, rig.session
    );
    let rows = owner_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].actor, "watchdog");
    assert!(rows[0].actor_slot.value().is_none());
    assert!(rows[0].target.is_none());
    assert_eq!(rows[0].reference.as_deref(), Some(episode));
    assert_eq!(rows[0].summary.as_deref(), Some(text.as_str()));
    steps.steps(2);
    assert_eq!(owner_rows().len(), 1);
    assert!(!rig.received().contains("dialog: "), "no self-pulse");
    assert!(daemon.stop().success());
    let mut daemon = Daemon::start(&rig, "dialogowner2");
    let mut steps = Stepper::new(&rig.sock, "dialogowner2");
    steps.ready();
    steps.steps(3);
    assert_eq!(owner_rows().len(), 1, "restart preserves receipt");
    rig.kill_tools(&rig.main_pane);
    steps.step();
    rig.start(&rig.main_pane, "main", "claude");
    steps.steps(5);
    let rows = owner_rows();
    assert_eq!(rows.len(), 2, "new episode is told again");
    assert_ne!(rows[1].reference, rows[0].reference);
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_watchdog_clears_the_open_episode_on_recovery_or_a_new_start() {
    use ae::harness_state::{HarnessState, classify};
    use ae::tool::ToolKind;

    for why in ["recovered", "boundary"] {
        let rig = dialog_rig(&format!("dialogclose{why}"));
        if why == "recovered" {
            super::autoreseat::prepare_limitstop_playback(
                &rig,
                "claude",
                "What do you want to do?\nUnrecognized vendor screen\n",
            );
        } else {
            dialog_unreadable_claude(&rig);
        }
        let pane = rig.seat("spawned.0", "scout", "claude");
        assert_eq!(
            classify(&rig.capture(&pane), ToolKind::Claude),
            HarnessState::Unknown
        );
        let first = rig.tool_pid(&pane, "claude").expect("first start");
        let mut daemon = Daemon::start(&rig, "dialogclose");
        let mut steps = Stepper::new(&rig.sock, "dialogclose");
        steps.ready();
        steps.steps(2);
        let opened = dialog_rows(&rig, "dialog-stuck");
        assert_eq!(opened.len(), 1, "{why}: one open episode");
        let episode = opened[0].reference.as_deref().expect("minted episode");
        assert!(dialog_rows(&rig, "dialog-stuck-cleared").is_empty());

        let deadline = Instant::now() + BOUND;
        if why == "recovered" {
            fs::write(
                rig.scratch.join("limitstop-before.txt"),
                include_str!("../fixtures/harness-state/claude-idle-167x40.txt"),
            )
            .expect("draw the known idle frame in the same process");
            while classify(&rig.capture(&pane), ToolKind::Claude) != HarnessState::Idle {
                assert!(Instant::now() < deadline, "idle frame was not drawn");
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(rig.tool_pid(&pane, "claude"), Some(first));
        } else {
            rig.kill_tools(&pane);
            steps.step();
            assert!(
                dialog_rows(&rig, "dialog-stuck-cleared").is_empty(),
                "missing start holds"
            );
            // A direct tool start from the fixture's shell records no conversation
            // decision: the sampled start change must itself close the old episode.
            let line = format!(
                "{} {}",
                ae::launch::shell_quote(&rig.scratch.join("tools/claude").display().to_string()),
                ae::launch::shell_quote(&rig.scratch.join("claude.pl").display().to_string()),
            );
            assert!(rig.tmux(&["send-keys", "-t", &pane, &line, "Enter"]).0);
            let deadline = Instant::now() + BOUND;
            loop {
                if let Some(pid) = rig.tool_pid(&pane, "claude")
                    && pid != first
                    && rig.scratch.join(format!("drawn.{pid}")).is_file()
                    && rig.capture(&pane).trim() == "fake agent is starting"
                {
                    break;
                }
                assert!(Instant::now() < deadline, "replacement frame was not drawn");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        assert!(rig.tmux(&["clear-history", "-t", &pane]).0);
        steps.step();
        let cleared = dialog_rows(&rig, "dialog-stuck-cleared");
        assert_eq!(cleared.len(), 1, "{why}: watchdog writes the close");
        let row = &cleared[0];
        assert_eq!(row.actor, "watchdog");
        assert_eq!(row.target.as_deref(), Some("scout"));
        assert_eq!(row.target_slot.value(), Some("spawned.0"));
        assert_eq!(row.target_session.value(), Some(rig.session.as_str()));
        assert_eq!(row.target_session_id.value(), Some(DIALOG_SESSION));
        assert_eq!(row.target_pane.as_deref(), Some(pane.as_str()));
        assert_eq!(row.reference.as_deref(), Some(episode));
        assert_eq!(row.summary.as_deref(), Some(format!("why={why}").as_str()));
        steps.step();
        assert_eq!(
            dialog_rows(&rig, "dialog-stuck-cleared").len(),
            1,
            "close once"
        );
        assert!(daemon.stop().success());
    }
}

// Draw the vendor captures in the real watchdog's private pane. The existing
// playback fixture waits for a row in the frame it has just drawn; each of
// these Claude captures supplies a visible readiness marker.
const DRAWN_IDLE_NO_STATUS: &str =
    include_str!("../fixtures/dialoganswer-false-stuck/idle-no-status.txt");
const DRAWN_IDLE_HINT_ABOVE: &str =
    include_str!("../fixtures/dialoganswer-false-stuck/idle-clearhint-above.txt");
const DRAWN_DRAFT: &str =
    include_str!("../fixtures/dialoganswer-false-stuck/draft-clearhint-above.txt");
const CLAUDE_PERMISSION: &str = include_str!("../fixtures/dialoganswer-false-stuck/permission.txt");

fn dialog_claude_playback(rig: &Rig, screen: &str, marker: &str) -> String {
    let config = rig.scratch.join("config");
    let contents = fs::read_to_string(&config).expect("fixture config");
    fs::write(&config, format!("{contents}auto_trust = off\n"))
        .expect("only the owner can answer a trust prompt in this test");
    super::autoreseat::prepare_limitstop_playback(rig, "claude", screen);
    let playback = rig.scratch.join("claude.pl");
    let script = fs::read_to_string(&playback).expect("existing playback fixture");
    fs::write(playback, script.replace("What do you want to do?", marker))
        .expect("playback readiness marker in every frame under test");
    rig.seat_rows("spawned.2", "scout", "claude", "claude");
    let pane = rig.new_pane("spawned.2", "scout");
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "200", "-y", "60"])
            .0
    );
    rig.start(&pane, "spawned.2", "claude");
    assert!(rig.tmux(&["clear-history", "-t", &pane]).0);
    pane
}

/// [`DRAWN_IDLE_NO_STATUS`] with a row that no reader knows in place of its
/// finished row: the box is drawn, and the frame proves neither rest nor a turn.
fn drawn_unread_composer() -> String {
    const DONE: &str = "✻ Worked for 0s · done 9:06 PM · 1 shell still running";
    let frame = DRAWN_IDLE_NO_STATUS.replace(DONE, "Unrecognized vendor state");
    assert_ne!(frame, DRAWN_IDLE_NO_STATUS, "SETUP: the finished row");
    frame
}

fn drawn_claude_never_opens(tag: &str, screen: &str, marker: &str) {
    let rig = dialog_rig(tag);
    let pane = dialog_claude_playback(&rig, screen, marker);
    let pid = rig.tool_pid(&pane, "claude").expect("running Claude");
    assert!(
        rig.capture(&pane).contains(marker),
        "{tag}: the measured screen"
    );
    let mut daemon = Daemon::start(&rig, "dialog-drawn");
    let mut steps = Stepper::new(&rig.sock, "dialog-drawn");
    steps.ready();
    steps.steps(4);
    assert_eq!(rig.tool_pid(&pane, "claude"), Some(pid));
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "{tag}: a drawn composer needs no dialog-stuck episode"
    );
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_idle_without_a_status_line_never_opens_an_episode() {
    drawn_claude_never_opens(
        "dialognostatus",
        DRAWN_IDLE_NO_STATUS,
        "1 shell still running",
    );
}

#[test]
fn dialoganswer_idle_with_the_clear_hint_above_the_box_never_opens_an_episode() {
    drawn_claude_never_opens("dialogclearhint", DRAWN_IDLE_HINT_ABOVE, "new task? /clear");
}

#[test]
fn dialoganswer_a_fresh_claude_composer_never_opens_an_episode() {
    drawn_claude_never_opens(
        "dialogfresh",
        include_str!("../fixtures/claude-composer/claude-idle-2.1.330.esc"),
        "auto mode on",
    );
}

#[test]
fn dialoganswer_a_drawn_claude_draft_never_opens_an_episode() {
    drawn_claude_never_opens("dialogdraft", DRAWN_DRAFT, "a synthetic draft");
}

#[test]
fn dialoganswer_a_busy_claude_composer_without_a_status_line_never_opens_an_episode() {
    drawn_claude_never_opens(
        "dialogbusy",
        include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc"),
        "esc to interrupt",
    );
}

fn wait_dialog_claude_frame(rig: &Rig, pane: &str, marker: &str) {
    let deadline = Instant::now() + BOUND;
    while !rig.capture(pane).contains(marker) {
        assert!(Instant::now() < deadline, "frame {marker} was not drawn");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(rig.tmux(&["clear-history", "-t", pane]).0);
}

#[test]
fn dialoganswer_a_drawn_unknown_composer_resets_the_streak_and_recovers_the_episode() {
    use ae::harness_state::{HarnessState, classify};
    use ae::tool::ToolKind;

    let rig = dialog_rig("dialogdrawnclose");
    let pane = dialog_claude_playback(&rig, CLAUDE_PERMISSION, "Do you want to proceed?");
    let pid = rig.tool_pid(&pane, "claude").expect("running Claude");
    let mut daemon = Daemon::start(&rig, "dialog-drawn-close");
    let mut steps = Stepper::new(&rig.sock, "dialog-drawn-close");
    steps.ready();
    steps.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "two unknown readings"
    );

    let replacement = rig.scratch.join("limitstop-before.txt");
    fs::write(&replacement, drawn_unread_composer()).expect("draw the live composer");
    wait_dialog_claude_frame(&rig, &pane, "new task? /clear");
    assert_eq!(
        classify(&rig.capture(&pane), ToolKind::Claude),
        HarnessState::Unknown,
        "SETUP: this live composer lacks a frame verdict"
    );
    steps.step();
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "the composer resets the run of two"
    );

    fs::remove_file(&replacement).expect("restore the measured permission modal");
    wait_dialog_claude_frame(&rig, &pane, "Do you want to proceed?");
    steps.steps(2);
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "two new unknown readings"
    );
    steps.step();
    let opened = dialog_rows(&rig, "dialog-stuck");
    let [open] = opened.as_slice() else {
        panic!("one episode on the third fresh reading: {opened:?}");
    };
    assert!(
        open.summary
            .as_deref()
            .is_some_and(|text| text.starts_with("cause=unknown-3 "))
    );
    assert_eq!(open.target_pane.as_deref(), Some(pane.as_str()));

    fs::write(&replacement, drawn_unread_composer()).expect("restore the live composer again");
    wait_dialog_claude_frame(&rig, &pane, "new task? /clear");
    assert_eq!(
        classify(&rig.capture(&pane), ToolKind::Claude),
        HarnessState::Unknown
    );
    assert_eq!(rig.tool_pid(&pane, "claude"), Some(pid));
    steps.step();
    let closed = dialog_rows(&rig, "dialog-stuck-cleared");
    let [close] = closed.as_slice() else {
        panic!("the drawn composer closes the episode: {closed:?}");
    };
    assert_eq!(close.reference, open.reference);
    assert_eq!(close.target_session_id.value(), Some(DIALOG_SESSION));
    assert_eq!(close.target_slot.value(), Some("spawned.2"));
    assert_eq!(close.target_pane.as_deref(), Some(pane.as_str()));
    assert_eq!(close.summary.as_deref(), Some("why=recovered"));
    steps.steps(3);
    assert_eq!(dialog_rows(&rig, "dialog-stuck").len(), 1);
    assert_eq!(dialog_rows(&rig, "dialog-stuck-cleared").len(), 1);
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_a_typed_reseat_refusal_still_opens_at_a_drawn_unknown_composer() {
    use ae::harness_state::{HarnessState, classify};
    use ae::json::Value;
    use ae::tool::ToolKind;
    use std::io::Write as _;

    let rig = dialog_rig("dialogdrawnrefuse");
    let pane = dialog_claude_playback(&rig, &drawn_unread_composer(), "Unrecognized vendor state");
    let pid = rig.tool_pid(&pane, "claude").expect("running Claude");
    assert_eq!(
        classify(&rig.capture(&pane), ToolKind::Claude),
        HarnessState::Unknown
    );
    let mut daemon = Daemon::start(&rig, "dialog-drawn-refusal");
    let mut steps = Stepper::new(&rig.sock, "dialog-drawn-refusal");
    steps.ready();
    assert!(dialog_rows(&rig, "dialog-stuck").is_empty());

    // Seed the real journal route and typed refusal as external inputs. The
    // actual stepped watchdog, not the fixture, must write the open episode.
    let start = format!("spawned.2:{DIALOG_CLAUDE}:{pid}");
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("seat journal");
    for (action, reference, summary) in [
        (
            "conversation-new",
            format!("{start} - pending"),
            "start chose pending",
        ),
        (
            "auto-reseat-held",
            "attempt-1".to_owned(),
            "unknown-frame: held: frame unreadable",
        ),
    ] {
        let row = Value::obj([
            ("ts", Value::str(ae::time::Timestamp::now().to_string())),
            ("actor", Value::str("watchdog")),
            ("action", Value::str(action)),
            ("target", Value::str("scout")),
            ("target_slot", Value::str("spawned.2")),
            ("target_session", Value::str(&rig.session)),
            ("target_session_id", Value::str(DIALOG_SESSION)),
            ("target_pane", Value::str(&pane)),
            ("ref", Value::str(reference)),
            ("summary", Value::str(summary)),
        ]);
        writeln!(journal, "{row}").expect("append fixture row");
    }
    drop(journal);
    steps.step();
    let opened = dialog_rows(&rig, "dialog-stuck");
    let [open] = opened.as_slice() else {
        panic!("typed refusal opens on the first reading: {opened:?}");
    };
    assert!(
        open.summary
            .as_deref()
            .is_some_and(|text| text.starts_with("cause=reseat-refused "))
    );
    assert_eq!(open.target_pane.as_deref(), Some(pane.as_str()));
    steps.steps(4);
    assert_eq!(dialog_rows(&rig, "dialog-stuck").len(), 1);
    assert!(
        dialog_rows(&rig, "dialog-stuck-cleared").is_empty(),
        "a drawn composer is not recovery from the refusal"
    );
    assert_eq!(rig.tool_pid(&pane, "claude"), Some(pid));
    assert!(daemon.stop().success());
}

#[test]
fn dialoganswer_a_scrolled_human_draft_never_opens_an_episode() {
    for (tag, capture) in [
        (
            "dialogscrollabove",
            include_str!("../fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"),
        ),
        (
            "dialogscrollbelow",
            include_str!("../fixtures/harness-state/claude-scrolled-below-2.1.337-80x24.esc"),
        ),
        (
            "dialogscrollboth",
            include_str!("../fixtures/harness-state/claude-scrolled-both-2.1.337-80x24.esc"),
        ),
    ] {
        drawn_claude_never_opens(tag, capture, "bypass permissions on");
    }
}

fn dialog_codex_draft(rig: &Rig) -> u32 {
    use ae::dialog::{Reading, reading};
    use ae::harness_state::{Release, classify_seat};
    use ae::tool::ToolKind;

    let frame = include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
    let marker = "› fix the bug";
    dialog_role_main(rig, "codex");
    super::autoreseat::prepare_limitstop_playback(rig, "codex", frame);
    let playback = rig.scratch.join("codex.pl");
    let script = fs::read_to_string(&playback).expect("existing playback fixture");
    fs::write(playback, script.replace("What do you want to do?", marker))
        .expect("readiness marker in the measured draft");
    let pane = &rig.main_pane;
    assert!(
        rig.tmux(&["resize-window", "-t", pane, "-x", "80", "-y", "30"])
            .0
    );
    rig.start(pane, "main", "codex");
    assert!(rig.tmux(&["clear-history", "-t", pane]).0);
    let screen = rig.capture(pane);
    assert!(
        screen.contains(marker),
        "the held Codex draft remains visible"
    );
    for release in [Release::Unproven, Release::Current("0.174.0".into())] {
        let state = classify_seat(&screen, ToolKind::Codex, &release);
        assert_eq!(
            reading(Some(&screen), state, "codex"),
            Reading::Unknown,
            "SETUP: the healthy draft reads unknown"
        );
    }
    rig.tool_pid(pane, "codex").expect("running Codex")
}

#[test]
fn dialoganswer_codex_unknown_draft_opens_no_streak_episode_or_owner_notice() {
    let rig = dialog_rig("dialogcodexdraft");
    let pid = dialog_codex_draft(&rig);
    let screen = rig.capture(&rig.main_pane);
    let mut daemon = Daemon::start(&rig, "dialog-codex-draft");
    let mut steps = Stepper::new(&rig.sock, "dialog-codex-draft");
    steps.ready();
    steps.steps(4);
    assert_eq!(rig.tool_pid(&rig.main_pane, "codex"), Some(pid));
    // Ignore only empty rows at the end of the terminal capture.
    assert_eq!(
        rig.capture(&rig.main_pane).trim_end_matches('\n'),
        screen.trim_end_matches('\n'),
        "draft stays held"
    );
    assert!(
        dialog_rows(&rig, "dialog-stuck").is_empty(),
        "five unknown Codex draft readings must open no episode"
    );
    assert!(dialog_owner_rows(&rig).is_empty(), "no owner notice");
    assert!(daemon.stop().success());
}

// Feed the same external journal facts that the real fold already accepts.
// The stepped watchdog must write the episode and the owner notice itself.
fn dialog_codex_cause(rig: &Rig, pid: u32, cause: &str) {
    use ae::json::Value;
    use std::io::Write as _;

    let declared = "2026-12-22T06:00:00Z";
    let due = "2026-12-22T06:01:00Z";
    let target = |ts: &str, action: &str, reference: &str, summary: &str| {
        Value::obj([
            ("ts", Value::str(ts)),
            ("actor", Value::str("watchdog")),
            ("action", Value::str(action)),
            ("target", Value::str("lead")),
            ("target_slot", Value::str("main")),
            ("target_session", Value::str(&rig.session)),
            ("target_session_id", Value::str(DIALOG_SESSION)),
            ("target_pane", Value::str(&rig.main_pane)),
            ("ref", Value::str(reference)),
            ("summary", Value::str(summary)),
        ])
    };
    let rows = if cause == "reseat-refused" {
        [
            target(
                declared,
                "conversation-new",
                &format!("main:{DIALOG_SCOUT}:{pid} - pending"),
                "start chose pending",
            ),
            target(
                due,
                "auto-reseat-held",
                "attempt-1",
                "unknown-frame: held: frame unreadable",
            ),
        ]
    } else {
        [
            Value::obj([
                ("ts", Value::str(declared)),
                ("actor", Value::str("lead")),
                ("actor_slot", Value::str("main")),
                ("actor_session", Value::str(&rig.session)),
                ("actor_session_id", Value::str(DIALOG_SESSION)),
                ("action", Value::str("state")),
                ("ref", Value::str("working")),
                ("quiet_until", Value::str(due)),
                ("summary", Value::str("test job, see its exit file")),
            ]),
            target(due, "quiet-expired", "expired", "the bound expired"),
        ]
    };
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("seat journal");
    for row in rows {
        writeln!(journal, "{row}").expect("append fixture row");
    }
}

#[test]
fn dialoganswer_codex_unknown_draft_retains_refusal_and_past_bound() {
    for cause in ["reseat-refused", "past-bound"] {
        let rig = dialog_rig(&format!("dialogcodex{cause}"));
        let pid = dialog_codex_draft(&rig);
        let screen = rig.capture(&rig.main_pane);
        let mut daemon = Daemon::start(&rig, "dialog-codex-cause");
        let mut steps = Stepper::new(&rig.sock, "dialog-codex-cause");
        steps.ready();
        assert!(dialog_rows(&rig, "dialog-stuck").is_empty());
        assert!(dialog_owner_rows(&rig).is_empty());
        dialog_codex_cause(&rig, pid, cause);
        steps.step();
        let opened = dialog_rows(&rig, "dialog-stuck");
        let [open] = opened.as_slice() else {
            panic!("a Codex {cause} episode opens on the second reading: {opened:?}");
        };
        let expected = format!("cause={cause} start=main:{DIALOG_SCOUT}:{pid} ");
        assert!(
            open.summary
                .as_deref()
                .is_some_and(|text| text.starts_with(&expected)),
            "{open:?}"
        );
        assert_eq!(open.target_pane.as_deref(), Some(rig.main_pane.as_str()));
        let notices = dialog_owner_rows(&rig);
        let [notice] = notices.as_slice() else {
            panic!("one owner notice for {cause}: {notices:?}");
        };
        assert!(open.reference.is_some());
        assert_eq!(notice.reference, open.reference);
        assert_eq!(rig.tool_pid(&rig.main_pane, "codex"), Some(pid));
        assert_eq!(
            rig.capture(&rig.main_pane).trim_end_matches('\n'),
            screen.trim_end_matches('\n'),
            "same held draft"
        );
        assert!(daemon.stop().success());
    }
}

#[test]
fn dialoganswer_codex_recognized_dialog_readers_still_win() {
    use ae::dialog::{Reading, reading};
    use ae::harness_state::{HarnessState, classify};
    use ae::tool::ToolKind;

    for screen in [
        include_str!("../fixtures/codex-trust/codex-trust-modal-80x24.txt"),
        include_str!("../fixtures/dialogseat/codex-0.171.0-login-120x40.txt"),
        include_str!("../fixtures/codex-warning/startup-80.txt"),
    ] {
        let state = classify(screen, ToolKind::Codex);
        assert_eq!(state, HarnessState::Unknown);
        assert_eq!(reading(Some(screen), state, "codex"), Reading::Dialog);
    }
}

// limitseen, frozen acceptance: the orchestrator main at the December limit menu,
// its sweep on, under the real stepped daemon. No test here writes a `limit` or
// an attempt: each row that is counted is the product's own.
const LIMITSEEN_FRAME: &str =
    include_str!("../fixtures/claude-limit-menu/claude-limit-menu-fable-2026-12-25-180col.txt");
const LIMITSEEN_CHARTER: &str = include_str!("../../contrib/aeorchestrator/orchestrator.config");
const LIMITSEEN_CONVERSATION: &str = "33333333-3333-4333-8333-333333333333";
const LIMITSEEN_FACT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"The compass word is olive.\"}}\n";

struct LimitSeat {
    rig: Rig,
    home: std::path::PathBuf,
    carried: std::path::PathBuf,
    pid: u32,
}

/// Both logins on one model, `policy` in the workspace section, and login b as the
/// one declared candidate of login a.
fn limitseen_route(rig: &Rig, policy: &str) {
    let config = rig.scratch.join("config");
    let mut text = String::new();
    for line in fs::read_to_string(&config).expect("fixture config").lines() {
        match line.strip_suffix('"') {
            Some(command) if line.starts_with("fake-claude-") => {
                text.push_str(command);
                text.push_str(" --model claude-opus-5\"\n");
            }
            _ => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    fs::write(
        &config,
        format!("{text}{policy}\n[auto_reseat]\nfake-claude-a = fake-claude-b\n"),
    )
    .expect("the declared route");
}

/// The recorded main seat is the orchestrator of its session, on login a, with a
/// known conversation and the sweep of the incident.
fn limitseen_role(rig: &Rig, work: &Path) {
    use std::fmt::Write as _;

    let overlay = rig.scratch.join("orchestrator.config");
    fs::write(&overlay, LIMITSEEN_CHARTER).expect("seat charter");
    let mut meta = String::new();
    for line in rig.meta().lines() {
        let key = line.split_once('=').map_or(line, |(key, _)| key);
        match key {
            "seat.main" => meta.push_str("seat.main=orchestrator"),
            "profile.main" => meta.push_str("profile.main=fake-claude-a"),
            "agent_bin.main" => meta.push_str("agent_bin.main=claude"),
            "work_dir" => write!(meta, "work_dir={}", work.display()).expect("the work directory"),
            _ => meta.push_str(line),
        }
        meta.push('\n');
    }
    fs::write(
        rig.dir.join("meta"),
        format!(
            "{meta}session_id={DIALOG_SESSION}\nlaunch_id.main={LIMITSEEN_CONVERSATION}\n\
             harness_session.main={LIMITSEEN_CONVERSATION}\nmeta_agent=true\n\
             local_config={}\nsweep_sec=300\n",
            overlay.display()
        ),
    )
    .expect("the proved role main");
}

/// The orchestrator main on login a, at the drawn menu, with login b declared as
/// its one candidate on the same model. Both logins read 2 percent, so only the
/// drawn limit can start a move. `policy` is the workspace's own rows.
fn limitseen_seat(tag: &str, policy: &str) -> LimitSeat {
    let rig = Rig::new(tag);
    let scratch = fs::canonicalize(&rig.scratch).expect("canonical scratch");
    let (work, home) = (scratch.join("work"), scratch.join("home"));
    fs::create_dir_all(&home).expect("private home");
    let project = ae::carry::project_key(&work);
    let store = |login: &str| {
        scratch
            .join(login)
            .join("projects")
            .join(&project)
            .join(format!("{LIMITSEEN_CONVERSATION}.jsonl"))
    };
    let source = store("home-a");
    fs::create_dir_all(source.parent().expect("project directory")).expect("source store");
    fs::create_dir_all(scratch.join("home-b")).expect("other login");
    fs::write(&source, LIMITSEEN_FACT).expect("source transcript");
    let now = ae::time::Timestamp::now().epoch();
    for login in ["home-a", "home-b"] {
        fs::write(
            scratch.join(login).join(".claude.json"),
            format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","group":"weekly_all","percent":2,"resets_at":"{}","scope":null}}]}}}}}}"#,
                now * 1_000,
                ae::time::Timestamp::from_epoch(now + 86_400),
            ),
        )
        .expect("a login with room");
    }

    limitseen_route(&rig, policy);
    limitseen_role(&rig, &work);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.dir.join("send"))
        .expect("the session's send");

    let pane = rig.main_pane.as_str();
    let work = work.to_str().expect("plain fixture path");
    // As a launch does: the shell starts in the work directory with this root.
    let shell = format!(
        "exec env AE_HOME={} HOME={} /bin/sh",
        rig.scratch.display(),
        home.display()
    );
    for args in [
        &[
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            DIALOG_SESSION,
        ][..],
        &["resize-window", "-t", pane, "-x", "180", "-y", "50"][..],
        &["respawn-pane", "-k", "-t", pane, "-c", work, &shell][..],
        &["set-option", "-p", "-t", pane, "@ae_agent", "orchestrator"][..],
    ] {
        assert!(rig.tmux(args).0, "{args:?}");
    }
    // Only this start draws the menu. A later start runs the ordinary fake.
    let script = rig.scratch.join("claude.pl");
    let ordinary = fs::read(&script).expect("ordinary Claude fake");
    super::autoreseat::prepare_limitstop_playback(&rig, "claude", LIMITSEEN_FRAME);
    rig.start(pane, "main", "claude");
    fs::write(&script, ordinary).expect("the successor's fake");
    wait_dialog_claude_frame(&rig, pane, "enter to confirm");
    let frame = rig.capture(pane);
    assert!(
        frame.lines().any(|row| row == "▔".repeat(180)),
        "the rule fills one row:\n{frame}"
    );
    assert!(ae::watchdog::limit_menu_idle(&frame, "claude"), "{frame}");
    let pid = rig.tool_pid(pane, "claude").expect("the limited tool");
    let seat = LimitSeat {
        home,
        carried: store("home-b"),
        pid,
        rig,
    };
    assert_eq!(seat.limits().len(), 0, "SETUP: no limit is journaled");
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 0);
    seat
}

impl LimitSeat {
    fn rows(&self, action: &str) -> Vec<ae::events::Event> {
        dialog_rows(&self.rig, action)
            .into_iter()
            .filter(|row| {
                ae::watchdog::event_is_addressed_to(row, &self.rig.session, "main", "orchestrator")
            })
            .collect()
    }

    fn limits(&self) -> Vec<ae::events::Event> {
        self.rows("limit")
    }

    fn releases(&self) -> usize {
        self.rows("alert-cleared")
            .iter()
            .filter(|row| {
                row.summary
                    .as_deref()
                    .is_some_and(|text| text.starts_with("usage limit cleared"))
            })
            .count()
    }

    /// The limited tool got no byte: no sweep text, no other text and no key.
    fn assert_untyped(&self) {
        let typed = fs::read(self.rig.scratch.join("limitstop-playback-received"))
            .expect("playback receipt");
        assert!(typed.is_empty(), "{}", String::from_utf8_lossy(&typed));
        assert!(self.rows("sweep-nudge").is_empty(), "{}", self.rig.events());
    }

    fn said(&self) -> String {
        format!(
            "{}\n{}",
            self.rig.events(),
            fs::read_to_string(self.rig.scratch.join("step-err")).unwrap_or_default()
        )
    }
}

/// The owner's night, whole: the first cycle writes the one limit, the next cycle
/// starts the move, and the same conversation goes on under the other login.
#[test]
fn limitseen_the_orchestrator_moves_by_itself_from_the_december_menu() {
    let seat = limitseen_seat(
        "limitseenmove",
        "auto_reseat = all\nauto_reseat_at = 95\nauto_reseat_grace_secs = 0",
    );
    let rig = &seat.rig;
    let mut daemon = Daemon::start_at(rig, "limitseen-move", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "limitseen-move");
    steps.ready();
    let limits = seat.limits();
    let [limit] = limits.as_slice() else {
        panic!("the first cycle writes one limit: {}", seat.said());
    };
    assert_eq!(limit.actor, "watchdog");
    assert!(
        limit
            .summary
            .as_deref()
            .is_some_and(|text| text.contains("You've hit your Fable limit")),
        "{limit:?}"
    );
    assert!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty());
    seat.assert_untyped();

    steps.step();
    let attempts = seat.rows(ae::autoreseat::ATTEMPT_ACTION);
    let [attempt] = attempts.as_slice() else {
        panic!("the next cycle starts the move: {}", seat.said());
    };
    assert_eq!(attempt.actor, "watchdog");
    assert_eq!(
        attempt.reference.as_deref(),
        Some(limit.ts.to_string().as_str()),
        "the move belongs to the limit that the daemon wrote"
    );

    let moved = steps.step_until(|| !seat.rows(ae::autoreseat::DONE_ACTION).is_empty());
    assert!(moved.is_some(), "no move: {}", seat.said());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), LIMITSEEN_CONVERSATION);
    assert!(
        rig.launched()
            .contains(&format!("--resume {LIMITSEEN_CONVERSATION}")),
        "{}",
        rig.launched()
    );
    assert_eq!(
        fs::read_to_string(&seat.carried).expect("the carried transcript"),
        LIMITSEEN_FACT
    );
    let successor = rig.tool_pid(&rig.main_pane, "claude");
    assert!(
        successor.is_some_and(|pid| pid != seat.pid),
        "{successor:?}"
    );
    assert_eq!(seat.limits().len(), 1, "{}", seat.said());
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 1);
    let typed =
        fs::read(rig.scratch.join("limitstop-playback-received")).expect("playback receipt");
    assert!(typed.is_empty(), "the limited tool was never typed into");
    let _ = daemon.stop();
}

/// Automatic moves off, sweep on: one event while the menu stands, across a
/// restart of the watchdog too; one release; and a new event for a new limit.
#[test]
fn limitseen_the_orchestrator_books_one_limit_per_episode_across_a_restart() {
    let seat = limitseen_seat("limitseenonce", "quota = off\nauto_reseat = off");
    let rig = &seat.rig;
    let mut daemon = Daemon::start_at(rig, "limitseen-once-1", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "limitseen-once-1");
    steps.ready();
    assert_eq!(seat.limits().len(), 1, "first sight: {}", seat.said());
    steps.steps(2);
    assert_eq!(seat.limits().len(), 1, "it stands: {}", seat.said());
    let _ = daemon.stop();

    let mut daemon = Daemon::start_at(rig, "limitseen-once-2", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "limitseen-once-2");
    steps.ready();
    steps.step();
    assert_eq!(seat.limits().len(), 1, "restarted: {}", seat.said());
    assert_eq!(seat.releases(), 0, "{}", seat.said());
    seat.assert_untyped();

    let clear = rig.scratch.join("limitstop-clear");
    fs::write(&clear, "").expect("the vendor lifts the limit");
    wait_dialog_claude_frame(rig, &rig.main_pane, "Usage restored");
    steps.steps(2);
    assert_eq!(seat.releases(), 1, "one release: {}", seat.said());
    assert_eq!(seat.limits().len(), 1);

    fs::remove_file(&clear).expect("the next limit");
    wait_dialog_claude_frame(rig, &rig.main_pane, "enter to confirm");
    steps.steps(2);
    assert_eq!(seat.limits().len(), 2, "a new episode: {}", seat.said());
    assert!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty());
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    let _ = daemon.stop();
}

/// Leave the seat's name, slot and login, and take the orchestrator's role away.
fn limitseen_ordinary(rig: &Rig) {
    let mut meta = String::new();
    for line in rig.meta().lines() {
        if !["meta_agent=", "local_config=", "sweep_sec="]
            .iter()
            .any(|key| line.starts_with(key))
        {
            meta.push_str(line);
            meta.push('\n');
        }
    }
    fs::write(rig.dir.join("meta"), meta).expect("an ordinary main seat");
}

/// The attention reason that `ae list` gives the main seat.
fn limitseen_listed(rig: &Rig) -> Option<String> {
    let pane = rig.main_pane.as_str();
    let (code, out, err) = rig.run_top(pane, &["list", "--all", "--json"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let fleet = ae::json::parse(&out).expect("list JSON");
    let rows = |value: Option<&ae::json::Value>| match value {
        Some(ae::json::Value::Arr(rows)) => rows.clone(),
        other => panic!("no such list: {other:?} in {out}"),
    };
    let sessions = rows(fleet.get("sessions"));
    let session = sessions
        .iter()
        .find(|row| row.get_str("name") == Some(rig.session.as_str()))
        .expect("the listed session");
    let agents = rows(session.get("agents"));
    let main = agents
        .iter()
        .find(|row| row.get_str("name") == Some("orchestrator"))
        .expect("the listed main seat");
    main.get_str("reason").map(str::to_owned)
}

/// Rulings L1a and L1b: a limit that stands across a new session start is booked
/// again, because `ae list` reads nothing older than the start; a restarted
/// watchdog alone books nothing; and a clean read after a restart releases it.
#[test]
fn limitseen_a_new_session_start_lists_the_standing_limit_again() {
    for (tag, ordinary) in [("limitseenstart", false), ("limitseenstartord", true)] {
        let seat = limitseen_seat(tag, "quota = off\nauto_reseat = off");
        let rig = &seat.rig;
        if ordinary {
            limitseen_ordinary(rig);
        }
        let watch = |step: &str, wanted: usize| {
            let channel = format!("{tag}-{step}");
            let mut daemon = Daemon::start_at(rig, &channel, &seat.home);
            let mut steps = Stepper::new(&rig.sock, &channel);
            steps.ready();
            steps.steps(2);
            assert_eq!(seat.limits().len(), wanted, "{channel}: {}", seat.said());
            let _ = daemon.stop();
        };
        watch("first", 1);
        assert_eq!(limitseen_listed(rig).as_deref(), Some("limit"), "{tag}");

        // The session starts anew, a second after that row at the earliest.
        let booked = seat.limits()[0].ts.epoch();
        let deadline = Instant::now() + BOUND;
        while ae::time::Timestamp::now().epoch() <= booked {
            assert!(Instant::now() < deadline, "the clock stands still");
            std::thread::sleep(Duration::from_millis(50));
        }
        let started = ae::time::Timestamp::now().epoch();
        let meta = rig.meta();
        assert!(!meta.contains("\nstarted="), "SETUP: one start row");
        fs::write(rig.dir.join("meta"), format!("{meta}started={started}\n"))
            .expect("a new session start");
        assert_ne!(
            limitseen_listed(rig).as_deref(),
            Some("limit"),
            "SETUP: {tag}: the older row is out of view"
        );
        watch("started", 2);
        assert_eq!(limitseen_listed(rig).as_deref(), Some("limit"), "{tag}");
        watch("restarted", 2);
        assert_eq!(seat.releases(), 0, "{}", seat.said());

        let clear = rig.scratch.join("limitstop-clear");
        fs::write(&clear, "").expect("the vendor lifts the limit");
        wait_dialog_claude_frame(rig, &rig.main_pane, "Usage restored");
        watch("clean", 2);
        assert_eq!(seat.releases(), 1, "one release: {}", seat.said());
        fs::remove_file(&clear).expect("the next limit");
        wait_dialog_claude_frame(rig, &rig.main_pane, "enter to confirm");
        watch("again", 3);
        assert_eq!(seat.releases(), 1, "{}", seat.said());
    }
}

/// Attach one real client: a notice is drawn only for an attached client, and
/// the server's message log keeps what was drawn.
fn limitseen_viewer(rig: &Rig) {
    let attach = format!(
        "exec env -u TMUX tmux -S '{}' attach-session -t '={}'",
        rig.sock.display(),
        rig.session
    );
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "viewer", &attach]).0,
        "a viewer"
    );
    let target = format!("={}", rig.session);
    let deadline = Instant::now() + BOUND;
    while rig
        .tmux(&["list-clients", "-t", &target, "-F", "#{client_tty}"])
        .1
        .trim()
        .is_empty()
    {
        assert!(Instant::now() < deadline, "no client attached");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ruling L2: while the journal refuses the row, the human reads one notice, not
/// one for each cycle; and the row that lands at last brings no second one.
fn limitseen_told_once(rig: &Rig, channel: &str, home: &Path, notice: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    let told = || {
        rig.tmux(&["show-messages"])
            .1
            .lines()
            .filter(|line| line.contains(" message: [ae watchdog] ") && line.contains(notice))
            .count()
    };
    let journal = rig.dir.join("events.jsonl");
    let mode = |bits: u32| {
        fs::set_permissions(&journal, fs::Permissions::from_mode(bits)).expect("journal mode");
    };
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal)
        .expect("a journal");
    mode(0o444);
    assert!(
        fs::OpenOptions::new().append(true).open(&journal).is_err(),
        "SETUP: this user cannot append, so neither can the daemon"
    );
    limitseen_viewer(rig);
    let mut daemon = Daemon::start_at(rig, channel, home);
    let mut steps = Stepper::new(&rig.sock, channel);
    steps.ready();
    assert_eq!(told(), 1, "{channel}: told at first sight");
    steps.steps(3);
    assert_eq!(told(), 1, "{channel}: not again while writes fail");
    assert!(dialog_rows(rig, "limit").is_empty(), "nothing can land yet");
    mode(0o644);
    steps.steps(2);
    assert_eq!(dialog_rows(rig, "limit").len(), 1, "{}", rig.events());
    assert_eq!(told(), 1, "{channel}: the row that lands tells nothing new");
    let _ = daemon.stop();
}

#[test]
fn limitseen_a_usage_limit_is_told_once_while_its_write_fails() {
    for (tag, ordinary) in [("limitseentold", false), ("limitseentoldord", true)] {
        let seat = limitseen_seat(tag, "quota = off\nauto_reseat = off");
        if ordinary {
            limitseen_ordinary(&seat.rig);
        }
        limitseen_told_once(&seat.rig, tag, &seat.home, "hit its vendor usage limit");
    }
}

#[test]
fn limitseen_an_account_block_is_told_once_while_its_write_fails() {
    const BLOCK: &str =
        include_str!("../fixtures/vendorblock/opencode-copilot-quota-100x30.raw.txt");
    let rig = fixture("limitseenblock");
    super::autoreseat::prepare_limitstop_playback(&rig, "opencode", BLOCK);
    rig.seat_rows("spawned.0", "scout", "opencode", "opencode");
    let pane = rig.new_pane("spawned.0", "scout");
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "100", "-y", "31"])
            .0
    );
    rig.start(&pane, "spawned.0", "opencode");
    wait_dialog_claude_frame(&rig, &pane, "exceeded your monthly quota");
    let drawn = rig.capture(&pane);
    assert!(
        ae::watchdog::limit_notice(&drawn, "opencode").is_some(),
        "SETUP: the block is read from the live pane:\n{drawn}"
    );
    let home = rig.scratch.clone();
    limitseen_told_once(&rig, "limitseen-block", &home, "hit a vendor account block");
}

/// The write of the first sight fails, and the watchdog restarts before it can
/// be repeated: the next daemon writes the event, and no later one repeats it.
#[test]
fn limitseen_a_failed_limit_write_survives_a_watchdog_restart() {
    use std::os::unix::fs::PermissionsExt as _;

    let seat = limitseen_seat("limitseenwrite", "quota = off\nauto_reseat = off");
    let rig = &seat.rig;
    let journal = rig.dir.join("events.jsonl");
    let mode = |bits: u32| {
        fs::set_permissions(&journal, fs::Permissions::from_mode(bits)).expect("journal mode");
    };
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal)
        .expect("a journal");
    mode(0o444);
    assert!(
        fs::OpenOptions::new().append(true).open(&journal).is_err(),
        "SETUP: this user cannot append, so neither can the daemon"
    );
    for channel in ["limitseen-write-1", "limitseen-write-2"] {
        let mut daemon = Daemon::start_at(rig, channel, &seat.home);
        let mut steps = Stepper::new(&rig.sock, channel);
        steps.ready();
        steps.step();
        assert_eq!(seat.limits().len(), 0, "nothing can land yet");
        if channel == "limitseen-write-2" {
            mode(0o644);
            steps.step();
            assert_eq!(seat.limits().len(), 1, "written again: {}", seat.said());
            steps.steps(2);
            assert_eq!(seat.limits().len(), 1, "once: {}", seat.said());
        }
        let _ = daemon.stop();
    }
    let mut daemon = Daemon::start_at(rig, "limitseen-write-3", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "limitseen-write-3");
    steps.ready();
    steps.step();
    assert_eq!(seat.limits().len(), 1, "restarted: {}", seat.said());
    seat.assert_untyped();
    let _ = daemon.stop();
}

// secondmove, frozen acceptance: a seat that a completed move brought here, whose
// `alert-cleared` nobody wrote because the watchdog was down, reaches its next
// limit. The journal of that first move is the setup; every later row is the
// product's own.

/// The start that the first limit named: gone since the move.
const SECONDMOVE_OLD_START: &str = "main:44444444-4444-4444-8444-444444444444:4242";
/// Real 2.1.296 limit furniture: a limit drawn as a row over an empty box.
const SECONDMOVE_ROW_FRAME: &str =
    include_str!("../fixtures/harness-state/claude-limit-2.1.296-180x50.txt");

/// A login whose reading of `fetched` shows 2 percent.
fn secondmove_login(rig: &Rig, login: &str, fetched: i64) {
    let home = rig.scratch.join(login);
    fs::create_dir_all(&home).expect("a login");
    let resets = ae::time::Timestamp::from_epoch(fetched + 86_400);
    fs::write(
        home.join(".claude.json"),
        format!(
            r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","group":"weekly_all","percent":2,"resets_at":"{resets}","scope":null}}]}}}}}}"#,
            fetched * 1_000,
        ),
    )
    .expect("a login reading");
}

/// A seat on login a that left login b on a limit, at the drawn December menu.
/// Login b was read before that move only, so it is still at its limit. `third`
/// declares login c, with room, after b.
fn secondmove_seat(tag: &str, orchestrator: bool, third: bool) -> LimitSeat {
    let mut seat = limitseen_seat(
        tag,
        "auto_reseat = all\nauto_reseat_at = 95\nauto_reseat_grace_secs = 0",
    );
    let rig = &seat.rig;
    let now = ae::time::Timestamp::now().epoch();
    secondmove_login(rig, "home-b", now - 600);
    let config = rig.scratch.join("config");
    let mut text = String::new();
    for line in fs::read_to_string(&config).expect("the route").lines() {
        // The unpinned profile is no candidate of this test.
        if line.starts_with("fake-claude = ") {
            continue;
        }
        text.push_str(line);
        if third && line == "fake-claude-a = fake-claude-b" {
            text.push_str(", fake-claude-c");
        }
        text.push('\n');
        if third && line.starts_with("fake-claude-b = ") {
            text.push_str(
                &line
                    .replace("fake-claude-b", "fake-claude-c")
                    .replace("home-b", "home-c"),
            );
            text.push('\n');
        }
    }
    fs::write(&config, text).expect("the three logins");
    if third {
        secondmove_login(rig, "home-c", now);
        let carried = seat.carried.to_str().expect("plain fixture path");
        seat.carried = carried.replace("home-b", "home-c").into();
    }
    if !orchestrator {
        let mut meta = String::new();
        for line in rig.meta().lines() {
            if !["meta_agent=", "local_config=", "sweep_sec="]
                .iter()
                .any(|key| line.starts_with(key))
            {
                meta.push_str(line);
                meta.push('\n');
            }
        }
        fs::write(rig.dir.join("meta"), meta).expect("an ordinary main seat");
    }
    seat
}

/// The words the product journals for a limit whose notice is `cell`.
fn secondmove_words(cell: &str) -> String {
    format!(
        "{} — waits for a reset or a re-login: {cell}",
        ae::events::LIMIT_USAGE
    )
}

/// The journal of the first move, off login b, with no release: its limit
/// quoted `cell`.
fn secondmove_first_move(seat: &LimitSeat, cell: &str) {
    secondmove_limit_move(seat, cell, [900, 890, 300]);
}

/// [`secondmove_first_move`] whose limit, attempt and done are so many seconds old.
fn secondmove_limit_move(seat: &LimitSeat, cell: &str, ages: [i64; 3]) {
    let words = secondmove_words(cell);
    secondmove_history(seat, ("limit", SECONDMOVE_OLD_START, &words), ages);
    assert_eq!(seat.limits().len(), 1, "SETUP: {}", seat.rig.events());
}

/// A completed move off login b that `opener`, an action, `ref` and summary,
/// started: the opener, its attempt and its done, each `ages` seconds old.
fn secondmove_history(seat: &LimitSeat, opener: (&str, &str, &str), ages: [i64; 3]) {
    use std::io::Write as _;

    let now = ae::time::Timestamp::now().epoch();
    let stamp = |ago: i64| ae::time::Timestamp::from_epoch(now - ago).to_string();
    let [started, attempted, done] = ages;
    let key = stamp(started);
    let mut journal = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(seat.rig.dir.join("events.jsonl"))
        .expect("the journal");
    for (ago, action, reference, summary) in [
        (started, opener.0, opener.1, opener.2),
        (
            attempted,
            ae::autoreseat::ATTEMPT_ACTION,
            key.as_str(),
            "to fake-claude-a",
        ),
        (
            done,
            ae::autoreseat::DONE_ACTION,
            "fake-claude-b",
            "to fake-claude-a, carried",
        ),
    ] {
        writeln!(
            journal,
            r#"{{"ts":"{}","actor":"watchdog","action":"{action}","target":"orchestrator","ref":"{reference}","summary":"{summary}"}}"#,
            stamp(ago)
        )
        .expect("a journal row");
    }
    assert_eq!(seat.rows(ae::autoreseat::DONE_ACTION).len(), 1);
}

/// The notice that the seat's pane shows now.
fn secondmove_cell(seat: &LimitSeat) -> String {
    let frame = seat.rig.capture(&seat.rig.main_pane);
    ae::watchdog::limit_notice(&frame, "claude").expect("SETUP: a drawn limit")
}

/// The `ref` of a row, an empty one read as none.
fn secondmove_ref(row: &ae::events::Event) -> Option<&str> {
    row.reference.as_deref().filter(|value| !value.is_empty())
}

/// The second limit, whole: the row names the live start, the next cycle starts
/// a second move under that row's own key, and the seat lands on profile `to`.
fn secondmove_moves_again(seat: &LimitSeat, channel: &str, to: &str) {
    let rig = &seat.rig;
    let before = seat.limits().len();
    let mut daemon = Daemon::start_at(rig, channel, &seat.home);
    let mut steps = Stepper::new(&rig.sock, channel);
    steps.ready();
    let limits = seat.limits();
    assert_eq!(limits.len(), before + 1, "one new limit: {}", seat.said());
    let limit = &limits[before];
    let live = format!("main:{LIMITSEEN_CONVERSATION}:{}", seat.pid);
    assert_eq!(secondmove_ref(limit), Some(live.as_str()), "{limit:?}");

    steps.step();
    let attempts = seat.rows(ae::autoreseat::ATTEMPT_ACTION);
    let [_, attempt] = attempts.as_slice() else {
        panic!("the next cycle starts the second move: {}", seat.said());
    };
    assert_eq!(
        attempt.reference.as_deref(),
        Some(limit.ts.to_string().as_str()),
        "the second move belongs to the second limit"
    );
    let moved = steps.step_until(|| seat.rows(ae::autoreseat::DONE_ACTION).len() == 2);
    assert!(moved.is_some(), "no second move: {}", seat.said());
    assert_eq!(rig.meta_row("profile.main"), to);
    assert_eq!(rig.meta_row("harness_session.main"), LIMITSEEN_CONVERSATION);
    assert_eq!(
        fs::read_to_string(&seat.carried).expect("the carried transcript"),
        LIMITSEEN_FACT,
        "the same conversation goes on"
    );
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 2);
    let _ = daemon.stop();
}

/// S1 and S2: the menu is drawn live, so it names the start although its text is
/// exactly the one that the first limit quoted.
#[test]
fn secondmove_an_ordinary_seat_moves_again_from_the_same_menu_after_a_done() {
    let seat = secondmove_seat("secondmoveord", false, true);
    secondmove_first_move(&seat, &secondmove_cell(&seat));
    secondmove_moves_again(&seat, "secondmove-ord", "fake-claude-c");
}

/// Ruling 5: the orchestrator follows the same rule.
#[test]
fn secondmove_the_orchestrator_moves_again_from_the_same_menu_after_a_done() {
    let seat = secondmove_seat("secondmoveorch", true, true);
    secondmove_first_move(&seat, &secondmove_cell(&seat));
    secondmove_moves_again(&seat, "secondmove-orch", "fake-claude-c");
}

/// Draw the limit as a row, no menu, in the running limited tool.
fn secondmove_draw_row(seat: &LimitSeat) {
    secondmove_draw_row_of(seat, SECONDMOVE_ROW_FRAME);
}

fn secondmove_draw_row_of(seat: &LimitSeat, drawn: &str) {
    let rig = &seat.rig;
    // Without the vendor's own armed resume, which would hold any move, and on the
    // model that this seat's profile pins: ae holds a move off any other model.
    let drawn = drawn.replace("Opus 5.5", "Opus 5");
    let mut frame = String::new();
    for row in drawn.lines().filter(|row| {
        !row.contains("Usage limit reached") && !row.contains("Continuing automatically")
    }) {
        // The capture pads some rows to the pane's width. A longer notice put in such a
        // row would wrap and draw a blank row that no real frame has.
        frame.push_str(row.trim_end_matches(' '));
        frame.push('\n');
    }
    let clear = rig.scratch.join("limitstop-clear");
    fs::write(&clear, "").expect("close the menu");
    wait_dialog_claude_frame(rig, &rig.main_pane, "Usage restored");
    fs::write(rig.scratch.join("limitstop-frame.txt"), frame).expect("the row frame");
    fs::remove_file(&clear).expect("draw the row");
    wait_dialog_claude_frame(rig, &rig.main_pane, "bypass permissions on");
    let drawn = rig.capture(&rig.main_pane);
    assert!(!ae::watchdog::limit_menu_idle(&drawn, "claude"), "{drawn}");
    assert_eq!(
        ae::watchdog::limit_standing(&drawn, "claude"),
        ae::watchdog::LimitStanding::Stands,
        "SETUP: nothing but the start decides whether this seat may move:\n{drawn}"
    );
}

/// S2: the resumed tool draws the .156 row again. A fresh watchdog books it, but
/// it names no start, and no second move starts.
#[test]
fn secondmove_the_old_limit_row_drawn_again_starts_no_second_move() {
    let seat = secondmove_seat("secondmoveold", false, true);
    secondmove_draw_row(&seat);
    let old = "You've hit your weekly limit ? resets 1am (Europe/Berlin) \
        Use your limit reset to reset it now: clau.de/reset";
    assert_eq!(secondmove_cell(&seat), old);
    secondmove_first_move(&seat, old);
    secondmove_stays_on_the_old_limit(&seat, "secondmove-old");
    let limits = seat.limits();
    assert_eq!(
        limits[1].summary,
        Some(secondmove_words(&old.replace('?', "-")))
    );
}

/// S5: the first limit was the December menu, whose vendor row sits directly above
/// the dialog's rule, so its quote ends in that rule. The new start draws the same
/// row without the menu: it is the old limit, so no ref and no second move.
#[test]
fn secondmove_the_row_of_an_old_menu_drawn_alone_starts_no_second_move() {
    let seat = secondmove_seat("secondmoverule", false, true);
    let menu = secondmove_cell(&seat);
    secondmove_draw_row_of(
        &seat,
        &SECONDMOVE_ROW_FRAME.replace(
            "You've hit your weekly limit · resets 1am (Europe/Berlin)",
            "You've hit your Fable limit · resets Dec 28 at 3am (Europe/Vienna)",
        ),
    );
    let alone = secondmove_cell(&seat);
    let old = "You've hit your Fable limit ? resets Dec 28 at 3am (Europe/Vienna) \
        Use your limit reset to reset it now: clau.de/reset";
    assert_eq!(menu, old);
    assert_eq!(alone, old);
    // .156 replaced every non-ASCII character with '?' and clipped the quote
    // at 160 columns, including one space before the rule and the final '…'.
    let clipped = format!("{old} {}…", "?".repeat(158 - old.len()));
    secondmove_first_move(&seat, &clipped);
    secondmove_stays_on_the_old_limit(&seat, "secondmove-rule");
}

/// A fresh watchdog books the limit that the seat draws once, without a start, and
/// the seat stays where its first move brought it.
fn secondmove_stays_on_the_old_limit(seat: &LimitSeat, channel: &str) {
    let rig = &seat.rig;
    let mut daemon = Daemon::start_at(rig, channel, &seat.home);
    let mut steps = Stepper::new(&rig.sock, channel);
    steps.ready();
    steps.steps(3);
    let limits = seat.limits();
    let [_, again] = limits.as_slice() else {
        panic!("one row for the redrawn limit: {}", seat.said());
    };
    assert_eq!(secondmove_ref(again), None, "{again:?}");
    assert_eq!(
        seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(),
        1,
        "{}",
        seat.said()
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    let _ = daemon.stop();
}

/// The other side of S2, on the very same frame: a row whose text differs from
/// the seat's newest one names the start, and the seat moves again.
#[test]
fn secondmove_another_limit_row_after_a_done_moves_the_seat_again() {
    let seat = secondmove_seat("secondmovenew", false, true);
    secondmove_draw_row(&seat);
    secondmove_first_move(
        &seat,
        "You've hit your weekly limit · resets Dec 24 at 3am (Europe/Vienna)",
    );
    secondmove_moves_again(&seat, "secondmove-new", "fake-claude-c");
}

/// Ruling 4 for an ordinary seat: login b is still at its limit and nothing else
/// is declared, so the second limit is refused once and nothing moves.
#[test]
fn secondmove_an_ordinary_seat_with_no_usable_profile_is_refused_once() {
    let seat = secondmove_seat("secondmovenone", false, false);
    secondmove_first_move(&seat, &secondmove_cell(&seat));
    let rig = &seat.rig;
    let mut daemon = Daemon::start_at(rig, "secondmove-none", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "secondmove-none");
    steps.ready();
    steps.steps(3);
    let limits = seat.limits();
    let [_, limit] = limits.as_slice() else {
        panic!("one second limit: {}", seat.said());
    };
    let refusals = seat.rows(ae::autoreseat::REFUSED_ACTION);
    let [refused] = refusals.as_slice() else {
        panic!("one refusal: {}", seat.said());
    };
    assert_eq!(
        refused.reference.as_deref(),
        Some(limit.ts.to_string().as_str())
    );
    assert!(
        refused
            .summary
            .as_deref()
            .is_some_and(|text| text.contains("no usable candidate: fake-claude-b")),
        "{refused:?}"
    );
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 1);
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    let _ = daemon.stop();
}

/// The owner's notices that the orchestrator was not moved.
fn secondmove_owner_notices(rig: &Rig) -> Vec<ae::events::Event> {
    dialog_rows(rig, "chat")
        .into_iter()
        .filter(|row| {
            row.summary
                .as_deref()
                .is_some_and(|text| text.contains("orchestrator stays"))
        })
        .collect()
}

/// Ruling 4 for the orchestrator: the move is held, no attempt is spent, and the
/// owner reads one notice for the second limit, across a watchdog restart too.
#[test]
fn secondmove_the_orchestrator_with_no_usable_profile_tells_the_owner_once() {
    let seat = secondmove_seat("secondmovestay", true, false);
    secondmove_first_move(&seat, &secondmove_cell(&seat));
    let rig = &seat.rig;
    for channel in ["secondmove-stay-1", "secondmove-stay-2"] {
        let mut daemon = Daemon::start_at(rig, channel, &seat.home);
        let mut steps = Stepper::new(&rig.sock, channel);
        steps.ready();
        steps.steps(3);
        let limits = seat.limits();
        let [_, limit] = limits.as_slice() else {
            panic!("{channel}: one second limit: {}", seat.said());
        };
        let told = secondmove_owner_notices(rig);
        let [notice] = told.as_slice() else {
            panic!("{channel}: one owner notice: {}", seat.said());
        };
        assert_eq!(
            notice.reference.as_deref(),
            Some(limit.ts.to_string().as_str()),
            "{channel}: it belongs to the second limit"
        );
        let _ = daemon.stop();
    }
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 1);
    assert!(seat.rows(ae::autoreseat::REFUSED_ACTION).is_empty());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    seat.assert_untyped();
}

/// S4: one watchdog sees every move whole, and each login is at its limit from
/// the first frame, so no clean read ever releases the limit. The limited tool is
/// what every later start runs, too. A ring of logins leaves no other way out.
fn secondmove_always_limited(tag: &str, orchestrator: bool) -> LimitSeat {
    use std::io::Write as _;

    let seat = secondmove_seat(tag, orchestrator, true);
    let rig = &seat.rig;
    super::autoreseat::prepare_limitstop_playback(rig, "claude", LIMITSEEN_FRAME);
    let now = ae::time::Timestamp::now().epoch();
    secondmove_login(rig, "home-b", now);
    fs::OpenOptions::new()
        .append(true)
        .open(rig.scratch.join("config"))
        .and_then(|mut config| {
            writeln!(
                config,
                "fake-claude-b = fake-claude-c, fake-claude-a\n\
                 fake-claude-c = fake-claude-a, fake-claude-b"
            )
        })
        .expect("the ring of logins");
    seat
}

/// Each limit is one row under its own start and one move under its own key, and
/// the chain ends when every login was left at its limit.
fn secondmove_follows_the_limits(tag: &str, orchestrator: bool) {
    let seat = secondmove_always_limited(tag, orchestrator);
    let rig = &seat.rig;
    let done = || seat.rows(ae::autoreseat::DONE_ACTION).len();
    let live = || {
        let pid = rig.tool_pid(&rig.main_pane, "claude").expect("a live tool");
        format!("main:{}:{pid}", rig.meta_row("launch_id.main"))
    };
    let mut daemon = Daemon::start_at(rig, tag, &seat.home);
    let mut steps = Stepper::new(&rig.sock, tag);
    steps.ready();
    let mut starts = Vec::new();
    for (moves, login) in ["fake-claude-a", "fake-claude-b", "fake-claude-c"]
        .into_iter()
        .enumerate()
    {
        let booked = steps.step_until(|| seat.limits().len() > moves);
        assert!(booked.is_some(), "{login}: no limit row: {}", seat.said());
        assert_eq!(rig.meta_row("profile.main"), login, "{}", seat.said());
        let limits = seat.limits();
        assert_eq!(limits.len(), moves + 1, "{login}: {}", seat.said());
        let start = live();
        assert_eq!(
            secondmove_ref(&limits[moves]),
            Some(start.as_str()),
            "{login}: the row names the live start"
        );
        assert!(!starts.contains(&start), "{login}: a start of its own");
        starts.push(start);
        if login == "fake-claude-c" {
            break;
        }
        let moved = steps.step_until(|| done() > moves);
        assert!(moved.is_some(), "{login}: no move: {}", seat.said());
        let attempts = seat.rows(ae::autoreseat::ATTEMPT_ACTION);
        assert_eq!(attempts.len(), moves + 1, "{login}: {}", seat.said());
        assert_eq!(
            attempts[moves].reference.as_deref(),
            Some(limits[moves].ts.to_string().as_str()),
            "{login}: the move belongs to its own limit"
        );
    }
    // Ruling 4 and S6: a and b were left at their limits, so nothing moves any
    // more, although the feed shows room for both since they were left.
    for login in ["home-a", "home-b"] {
        secondmove_login(rig, login, ae::time::Timestamp::now().epoch());
    }
    steps.steps(3);
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 2);
    assert_eq!(seat.limits().len(), 3, "{}", seat.said());
    assert_eq!(done(), 2);
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-c");
    assert_eq!(live(), starts[2], "the last start stands");
    assert_eq!(seat.releases(), 0, "SETUP: no read was ever clean");
    assert_eq!(rig.meta_row("harness_session.main"), LIMITSEEN_CONVERSATION);
    assert_eq!(
        fs::read_to_string(&seat.carried).expect("the carried transcript"),
        LIMITSEEN_FACT
    );
    let _ = daemon.stop();
}

#[test]
fn secondmove_an_ordinary_seat_follows_limits_that_stand_from_the_first_frame() {
    secondmove_follows_the_limits("secondmoveringord", false);
}

#[test]
fn secondmove_the_orchestrator_follows_limits_that_stand_from_the_first_frame() {
    secondmove_follows_the_limits("secondmoveringorch", true);
}

/// S4 keeps the guard of S2: the new start draws the old row again under the same
/// watchdog, so the limit is booked again once, without that start, and no second
/// move starts.
#[test]
fn secondmove_the_old_row_in_the_new_start_of_a_watched_move_starts_none() {
    let seat = secondmove_always_limited("secondmovewatched", false);
    secondmove_draw_row(&seat);
    let rig = &seat.rig;
    let mut daemon = Daemon::start_at(rig, "secondmove-watched", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "secondmove-watched");
    steps.ready();
    let moved = steps.step_until(|| !seat.rows(ae::autoreseat::DONE_ACTION).is_empty());
    assert!(moved.is_some(), "SETUP: the first move: {}", seat.said());
    wait_dialog_claude_frame(rig, &rig.main_pane, "bypass permissions on");
    let successor = rig.tool_pid(&rig.main_pane, "claude");
    assert!(
        successor.is_some_and(|pid| pid != seat.pid),
        "{successor:?}"
    );
    steps.steps(4);
    let limits = seat.limits();
    let [first, again] = limits.as_slice() else {
        panic!("one row for each start: {}", seat.said());
    };
    assert_eq!(seat.releases(), 0, "SETUP: no read was ever clean");
    assert_eq!(again.summary, first.summary, "the same text");
    assert_eq!(secondmove_ref(again), None, "{again:?}");
    assert_eq!(
        seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(),
        1,
        "{}",
        seat.said()
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), successor);
    let _ = daemon.stop();
}

/// S4 refined: the watchdog books the limit, the move completes, and the new start
/// is clean. Its first read releases the limit once, in the same watchdog or in one
/// that started after the done row. The move's rows and its new launch are setup.
fn secondmove_a_clean_start_is_released_once(tag: &str, orchestrator: bool) {
    use std::io::Write as _;

    for restarts in [false, true] {
        let tag = format!("{tag}{}", u8::from(restarts));
        let seat = secondmove_seat(&tag, orchestrator, false);
        let rig = &seat.rig;
        let mut daemon = Daemon::start_at(rig, &tag, &seat.home);
        let mut steps = Stepper::new(&rig.sock, &tag);
        steps.ready();
        let limits = seat.limits();
        let [limit] = limits.as_slice() else {
            panic!("{tag}: the first cycle writes the limit: {}", seat.said());
        };
        assert!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty());

        if restarts {
            let _ = daemon.stop();
        }
        fs::write(rig.scratch.join("limitstop-clear"), "").expect("close the menu");
        wait_dialog_claude_frame(rig, &rig.main_pane, "Usage restored");
        let launch = |id: &str| format!("launch_id.main={id}\n");
        let meta = rig.meta();
        let moved = meta.replace(
            &launch(LIMITSEEN_CONVERSATION),
            &launch("55555555-5555-4555-8555-555555555555"),
        );
        assert_ne!(meta, moved, "SETUP: a start of its own");
        fs::write(rig.dir.join("meta"), moved).expect("the new start");
        let mut journal = fs::OpenOptions::new()
            .append(true)
            .open(rig.dir.join("events.jsonl"))
            .expect("the journal");
        let key = limit.ts.to_string();
        for (action, reference) in [
            (ae::autoreseat::ATTEMPT_ACTION, key.as_str()),
            (ae::autoreseat::DONE_ACTION, "fake-claude-b"),
        ] {
            writeln!(
                journal,
                r#"{{"ts":"{}","actor":"watchdog","action":"{action}","target":"orchestrator","ref":"{reference}","summary":"to fake-claude-a, carried"}}"#,
                ae::time::Timestamp::now()
            )
            .expect("a journal row");
        }
        assert_eq!(seat.releases(), 0, "SETUP: {}", seat.said());

        if restarts {
            let again = format!("{tag}-again");
            daemon = Daemon::start_at(rig, &again, &seat.home);
            steps = Stepper::new(&rig.sock, &again);
            steps.ready();
        } else {
            steps.step();
        }
        assert_eq!(seat.releases(), 1, "{tag}: the first read: {}", seat.said());
        steps.steps(2);
        assert_eq!(seat.releases(), 1, "{tag}: once: {}", seat.said());
        assert_eq!(seat.limits().len(), 1, "{tag}: {}", seat.said());
        let _ = daemon.stop();
    }
}

#[test]
fn secondmove_an_ordinary_seats_clean_start_after_a_done_is_released_once() {
    secondmove_a_clean_start_is_released_once("secondmovefreeord", false);
}

#[test]
fn secondmove_the_orchestrators_clean_start_after_a_done_is_released_once() {
    secondmove_a_clean_start_is_released_once("secondmovefreeorch", true);
}

/// S6: two logins, and the feed shows room for the one that was left, read after
/// the move. Its limit is under five hours old, so the seat does not go back.
fn secondmove_the_left_login_stays_out(tag: &str, orchestrator: bool) {
    let seat = secondmove_seat(tag, orchestrator, false);
    let rig = &seat.rig;
    secondmove_login(rig, "home-b", ae::time::Timestamp::now().epoch());
    // Ten minutes short of five hours, so a slow host stays on this side.
    secondmove_limit_move(&seat, &secondmove_cell(&seat), [17_400, 17_390, 300]);
    let mut daemon = Daemon::start_at(rig, tag, &seat.home);
    let mut steps = Stepper::new(&rig.sock, tag);
    steps.ready();
    steps.steps(3);
    assert_eq!(seat.limits().len(), 2, "{}", seat.said());
    assert_eq!(
        seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(),
        1,
        "no way back: {}",
        seat.said()
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    let refusals = seat.rows(ae::autoreseat::REFUSED_ACTION);
    let notices = secondmove_owner_notices(rig);
    if orchestrator {
        assert_eq!(notices.len(), 1, "one owner notice: {}", seat.said());
        assert!(refusals.is_empty(), "{refusals:?}");
    } else {
        let [refused] = refusals.as_slice() else {
            panic!("one refusal: {}", seat.said());
        };
        assert!(
            refused
                .summary
                .as_deref()
                .is_some_and(|text| text.contains("no usable candidate: fake-claude-b")),
            "{refused:?}"
        );
    }
    let _ = daemon.stop();
}

#[test]
fn secondmove_an_ordinary_seat_never_returns_to_a_limited_login_within_five_hours() {
    secondmove_the_left_login_stays_out("secondmovefiveord", false);
}

#[test]
fn secondmove_the_orchestrator_never_returns_to_a_limited_login_within_five_hours() {
    secondmove_the_left_login_stays_out("secondmovefiveorch", true);
}

/// S6: the five hours count from the LIMIT row, not from the attempt or the done
/// five minutes ago. After them the rule of today takes the good reading.
#[test]
fn secondmove_a_left_login_is_a_candidate_again_five_hours_after_its_limit_row() {
    for (tag, orchestrator) in [("secondmovefreeaord", false), ("secondmovefreeaorch", true)] {
        let seat = secondmove_seat(tag, orchestrator, false);
        secondmove_login(&seat.rig, "home-b", ae::time::Timestamp::now().epoch());
        secondmove_limit_move(&seat, &secondmove_cell(&seat), [18_060, 310, 300]);
        secondmove_moves_again(&seat, tag, "fake-claude-b");
    }
}

/// S6 binds a limit only: a login left for headroom 15 minutes ago is a candidate
/// at once when a later reading shows room, as today.
#[test]
fn secondmove_a_login_left_for_headroom_keeps_the_rule_of_today() {
    let seat = secondmove_seat("secondmoveroom", false, false);
    secondmove_login(&seat.rig, "home-b", ae::time::Timestamp::now().epoch());
    secondmove_history(
        &seat,
        ("auto-reseat-headroom", "", "headroom 95% weekly_all 7d"),
        [900, 890, 300],
    );
    secondmove_moves_again(&seat, "secondmove-room", "fake-claude-b");
}

/// N1, whole: the moved orchestrator resumes on login b, whose transcript shows the
/// old limit row over an idle box. Then login b draws its own menu in the same
/// start, with no clean read before it: one more limit row that names the start, and
/// a second move under it. The menu stands for what the owed turn brings; this
/// playback draws nothing that it is sent, so the turn itself is not judged here.
#[test]
fn nightlimit_the_orchestrator_moves_again_when_a_menu_follows_the_old_row() {
    let seat = secondmove_always_limited("nightlimitorch", true);
    secondmove_draw_row(&seat);
    let rig = &seat.rig;
    let done = || seat.rows(ae::autoreseat::DONE_ACTION).len();
    let mut daemon = Daemon::start_at(rig, "nightlimit-orch", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "nightlimit-orch");
    steps.ready();
    let moved = steps.step_until(|| done() == 1);
    assert!(moved.is_some(), "SETUP: the first move: {}", seat.said());
    wait_dialog_claude_frame(rig, &rig.main_pane, "bypass permissions on");
    let successor = rig
        .tool_pid(&rig.main_pane, "claude")
        .expect("the resumed tool");
    assert_ne!(successor, seat.pid, "SETUP: a start of its own");
    steps.steps(4);
    let limits = seat.limits();
    let [first, redrawn] = limits.as_slice() else {
        panic!("SETUP: one row for each start: {}", seat.said());
    };
    assert_eq!(redrawn.summary, first.summary, "SETUP: the old text");
    assert_eq!(secondmove_ref(redrawn), None, "SETUP: {redrawn:?}");
    assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 1);

    // The running tool goes from the row to the menu with no other frame between.
    let staged = rig.scratch.join("nightlimit-menu.txt");
    fs::write(&staged, LIMITSEEN_FRAME).expect("the menu frame");
    fs::rename(&staged, rig.scratch.join("limitstop-before.txt")).expect("draw the menu");
    wait_dialog_claude_frame(rig, &rig.main_pane, "enter to confirm");
    assert_eq!(
        rig.tool_pid(&rig.main_pane, "claude"),
        Some(successor),
        "SETUP: the same start"
    );
    let live = format!("main:{}:{successor}", rig.meta_row("launch_id.main"));
    let booked = steps.step_until(|| seat.limits().len() > 2);
    assert!(booked.is_some(), "the menu is no limit: {}", seat.said());
    let limits = seat.limits();
    assert_eq!(limits.len(), 3, "{}", seat.said());
    assert_eq!(secondmove_ref(&limits[2]), Some(live.as_str()));

    let again = steps.step_until(|| done() == 2);
    assert!(again.is_some(), "no second move: {}", seat.said());
    let attempts = seat.rows(ae::autoreseat::ATTEMPT_ACTION);
    assert_eq!(attempts.len(), 2, "{}", seat.said());
    assert_eq!(
        attempts[1].reference.as_deref(),
        Some(limits[2].ts.to_string().as_str()),
        "the second move belongs to the menu's own limit"
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-c");
    assert_eq!(rig.meta_row("harness_session.main"), LIMITSEEN_CONVERSATION);
    assert_eq!(seat.releases(), 0, "SETUP: no read was ever clean");
    let _ = daemon.stop();
}

/// The limited orchestrator with these `[workspace]` rows. The other login holds two
/// profiles on another model and effort level: `fake-claude-free`, listed first and
/// with one more permission flag, and `fake-claude-b`, which differs from the seat's
/// profile in nothing else. Only a `mapped` seat has an `[auto_reseat]` row.
fn orchdefault_seat(tag: &str, rows: &str, mapped: bool) -> LimitSeat {
    let seat = limitseen_seat(tag, &format!("auto_reseat_grace_secs = 0\n{rows}"));
    let config = seat.rig.scratch.join("config");
    let mut text = String::new();
    for line in fs::read_to_string(&config).expect("the route").lines() {
        if line == "[auto_reseat]" && !mapped {
            break;
        }
        let pinned = "--model claude-opus-5\"";
        if line.starts_with("fake-claude-a = ") && line.ends_with(pinned) {
            text.push_str(&line.replace(pinned, "--model claude-opus-5 --effort high\""));
        } else if line.starts_with("fake-claude-b = ") {
            let other = line.replace(pinned, "--model claude-sonnet-5 --effort medium\"");
            let free = other
                .replace("fake-claude-b = ", "fake-claude-free = ")
                .replace(" --model", " --dangerously-skip-permissions --model");
            text.push_str(&free);
            text.push('\n');
            text.push_str(&other);
        } else {
            text.push_str(line);
        }
        text.push('\n');
    }
    for (words, count) in [
        ("--model claude-opus-5 --effort high\"", 1),
        ("--model claude-sonnet-5 --effort medium\"", 2),
        ("--dangerously-skip-permissions", 1),
        ("[auto_reseat]", usize::from(mapped)),
    ] {
        assert_eq!(text.matches(words).count(), count, "SETUP: {words}: {text}");
    }
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("auto_reseat ="))
            .count(),
        usize::from(rows.starts_with("auto_reseat =")),
        "SETUP: only the row under test: {text}"
    );
    fs::write(&config, text).expect("the profiles under test");
    seat
}

/// Declare these logins in `[clients]`, login a as `login-a`.
fn defaultlogin_clients(rig: &Rig, logins: &[&str]) {
    use std::fmt::Write as _;

    let scratch = fs::canonicalize(&rig.scratch).expect("canonical scratch");
    let config = rig.scratch.join("config");
    let mut text = String::from("[clients]\n");
    for login in logins {
        let home = scratch.join(format!("home-{login}"));
        fs::create_dir_all(&home).expect("a declared login");
        writeln!(
            text,
            "login-{login} = {} config_home={}",
            scratch.join("tools/claude").display(),
            home.display()
        )
        .expect("a client");
    }
    text.push_str(&fs::read_to_string(&config).expect("the profiles under test"));
    fs::write(&config, text).expect("the clients");
}

/// The orchestrator moved onto login b at its limit number `count`, by one attempt, and
/// kept its conversation.
fn defaultlogin_moved(seat: &LimitSeat, count: usize) {
    let rig = &seat.rig;
    let limits = seat.limits();
    assert_eq!(limits.len(), count, "{}", seat.said());
    let attempts = seat.rows(ae::autoreseat::ATTEMPT_ACTION);
    let ([.., limit], [attempt]) = (limits.as_slice(), attempts.as_slice()) else {
        panic!("a limit and one attempt: {}", seat.said());
    };
    assert_eq!(
        attempt.reference.as_deref(),
        Some(limit.ts.to_string().as_str()),
        "the usage limit started the move"
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), LIMITSEEN_CONVERSATION);
    assert!(
        rig.launched()
            .contains(&format!("--resume {LIMITSEEN_CONVERSATION}")),
        "{}",
        rig.launched()
    );
    assert_eq!(
        fs::read_to_string(&seat.carried).expect("the carried transcript"),
        LIMITSEEN_FACT
    );
}

/// No `auto_reseat` row: the limited orchestrator moves onto the profile that differs in
/// model, effort level and login alone, keeps its conversation, and passes over the one
/// that adds a permission flag. The owner allowed the other login, by `account_copy` or
/// by a row of the `[auto_reseat]` map.
#[test]
fn orchdefault_the_orchestrator_moves_without_any_switch() {
    for (tag, rows, mapped) in [
        ("orchdefaultmove", "account_copy = login-a, login-b", false),
        ("defaultloginmap", "", true),
    ] {
        let seat = orchdefault_seat(tag, rows, mapped);
        let rig = &seat.rig;
        defaultlogin_clients(rig, &["a", "b"]);
        let mut daemon = Daemon::start_at(rig, tag, &seat.home);
        let mut steps = Stepper::new(&rig.sock, tag);
        steps.ready();
        let moved = steps.step_until(|| !seat.rows(ae::autoreseat::DONE_ACTION).is_empty());
        assert!(moved.is_some(), "{tag}: no move: {}", seat.said());
        defaultlogin_moved(&seat, 1);
        let _ = daemon.stop();
    }
}

/// The chat rows that tell the owner of a move that ae did not make.
fn defaultlogin_told(rig: &Rig) -> Vec<String> {
    dialog_rows(rig, "chat")
        .into_iter()
        .filter(|row| row.actor == "watchdog" && row.target.is_none())
        .filter_map(|row| row.summary)
        .filter(|text| text.contains("not moved"))
        .collect()
}

/// Two watchdogs watch one limit: no move starts, and the owner reads one notice.
fn defaultlogin_stays(seat: &LimitSeat, tag: &str) -> String {
    let rig = &seat.rig;
    for turn in ["1", "2"] {
        let channel = format!("{tag}-{turn}");
        let mut daemon = Daemon::start_at(rig, &channel, &seat.home);
        let mut steps = Stepper::new(&rig.sock, &channel);
        steps.ready();
        steps.steps(3);
        assert_eq!(seat.limits().len(), 1, "{channel}: {}", seat.said());
        assert_eq!(
            defaultlogin_told(rig).len(),
            1,
            "{channel}: {}",
            seat.said()
        );
        let _ = daemon.stop();
    }
    assert!(
        seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty(),
        "{}",
        seat.said()
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    assert!(!seat.carried.exists(), "nothing reached the other login");
    seat.assert_untyped();
    defaultlogin_told(rig).remove(0)
}

/// Every `account_copy` row that the notice prints, from the key to the end of its last
/// whole name, however the row is spaced.
fn defaultlogin_rows(told: &str) -> Vec<&str> {
    let label = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    told.match_indices("account_copy")
        .filter_map(|(at, key)| {
            let row = &told[at..];
            let value = row[key.len()..].trim_start().strip_prefix('=')?;
            let mut end = row.len() - value.len();
            loop {
                let name = row[end..].trim_start();
                let rest = name.trim_start_matches(label);
                end = row.len() - rest.len();
                match rest.strip_prefix(',') {
                    Some(next) => end = row.len() - next.len(),
                    None => return Some(&row[..end]),
                }
            }
        })
        .collect()
}

/// The owner puts `row` in the place of `old`, and the orchestrator moves at its limit
/// number `count`.
fn defaultlogin_allows(seat: &LimitSeat, channel: &str, (old, row): (&str, &str), count: usize) {
    let rig = &seat.rig;
    let config = rig.scratch.join("config");
    let text = fs::read_to_string(&config).expect("the config");
    assert_eq!(text.matches(old).count(), 1, "SETUP: {text}");
    fs::write(&config, text.replace(old, row)).expect("the owner's row");
    let mut daemon = Daemon::start_at(rig, channel, &seat.home);
    let mut steps = Stepper::new(&rig.sock, channel);
    steps.ready();
    let moved = steps.step_until(|| !seat.rows(ae::autoreseat::DONE_ACTION).is_empty());
    assert!(moved.is_some(), "no move: {}", seat.said());
    defaultlogin_moved(seat, count);
    let _ = daemon.stop();
}

/// The one way out crosses to a login that the owner never allowed: the seat stays, and
/// the one notice of each limit holds the row that allows it. That very row, written into
/// the config, starts the move.
#[test]
fn defaultlogin_the_notice_names_the_row_that_allows_the_other_login() {
    let seat = orchdefault_seat("defaultlogintold", "", false);
    let rig = &seat.rig;
    defaultlogin_clients(rig, &["a", "b"]);
    let told = defaultlogin_stays(&seat, "defaultlogin-told");
    let rows = defaultlogin_rows(&told);
    assert_eq!(rows, ["account_copy = login-a, login-b"], "{told}");

    // The limit ends and the next one starts: one more notice, in the same session.
    let mut daemon = Daemon::start_at(rig, "defaultlogin-next", &seat.home);
    let mut steps = Stepper::new(&rig.sock, "defaultlogin-next");
    steps.ready();
    let clear = rig.scratch.join("limitstop-clear");
    fs::write(&clear, "").expect("the vendor lifts the limit");
    wait_dialog_claude_frame(rig, &rig.main_pane, "Usage restored");
    steps.steps(2);
    assert_eq!(seat.releases(), 1, "SETUP: {}", seat.said());
    assert_eq!(defaultlogin_told(rig).len(), 1, "{}", seat.said());
    fs::remove_file(&clear).expect("the next limit");
    wait_dialog_claude_frame(rig, &rig.main_pane, "enter to confirm");
    steps.steps(4);
    assert_eq!(seat.limits().len(), 2, "SETUP: {}", seat.said());
    let again = defaultlogin_told(rig);
    assert_eq!(again.len(), 2, "{}", seat.said());
    assert_eq!(defaultlogin_rows(&again[1]), rows, "{}", again[1]);
    let _ = daemon.stop();

    let row = format!("[workspace]\n{}\n", rows[0]);
    defaultlogin_allows(&seat, "defaultlogin-allowed", ("[workspace]\n", &row), 2);
}

/// A row that exists is replaced and never doubled: the notice prints the whole new one,
/// the listed names in their order and then the missing one.
#[test]
fn defaultlogin_the_notice_replaces_a_row_that_exists() {
    let old = "account_copy = spare, login-b";
    let seat = orchdefault_seat("defaultloginreplace", old, false);
    defaultlogin_clients(&seat.rig, &["a", "b"]);
    let told = defaultlogin_stays(&seat, "defaultlogin-replace");
    let rows = defaultlogin_rows(&told);
    assert_eq!(rows, ["account_copy = spare, login-b, login-a"], "{told}");
    assert!(told.to_lowercase().contains("replace"), "{told}");
    defaultlogin_allows(&seat, "defaultlogin-replaced", (old, rows[0]), 1);
}

/// A row that is keyed twice, even when the last one lists both logins, or that ae cannot
/// read allows nothing and is repaired first: the notice says that and prints no row.
#[test]
fn defaultlogin_the_notice_asks_to_repair_a_broken_row() {
    for (tag, broken) in [
        (
            "defaultlogintwice",
            "account_copy = login-a\naccount_copy = login-a, login-b",
        ),
        ("defaultloginbroken", "account_copy login-a, login-b"),
    ] {
        let seat = orchdefault_seat(tag, broken, false);
        defaultlogin_clients(&seat.rig, &["a", "b"]);
        let told = defaultlogin_stays(&seat, tag);
        assert!(defaultlogin_rows(&told).is_empty(), "{tag}: {told}");
        assert!(told.contains("account_copy"), "{tag}: {told}");
        assert!(told.to_lowercase().contains("repair"), "{tag}: {told}");
    }
}

/// No row helps, so the one notice prints none: ae cannot prove the name of a login that
/// no `[clients]` row declares and says that, or the other login is spent as well. The
/// client `login-c` runs on neither login, so its name could only be a guess.
#[test]
fn defaultlogin_the_notice_prints_no_row_that_would_not_help() {
    for (tag, clients, spent) in [
        ("defaultloginnotarget", &["a", "c"][..], false),
        ("defaultloginnosource", &["b", "c"], false),
        ("defaultloginnoname", &["c"], false),
        ("defaultloginspent", &["a", "b", "c"], true),
    ] {
        let seat = orchdefault_seat(tag, "", false);
        let rig = &seat.rig;
        defaultlogin_clients(rig, clients);
        if spent {
            let login = rig.scratch.join("home-b/.claude.json");
            let text = fs::read_to_string(&login).expect("the reading of login b");
            let full = text.replace(r#""percent":2,"#, r#""percent":100,"#);
            assert_ne!(full, text, "SETUP: login b is spent");
            fs::write(&login, full).expect("a spent login");
        }
        let told = defaultlogin_stays(&seat, tag);
        assert!(defaultlogin_rows(&told).is_empty(), "{tag}: {told}");
        for words in ["cannot prove", "[clients]"] {
            assert_eq!(told.contains(words), !spent, "{tag}: {words}: {told}");
        }
        for name in ["a", "b", "c"] {
            assert!(
                (name != "c" && clients.contains(&name))
                    || !told.contains(&format!("login-{name}")),
                "{tag}: a guessed login-{name}: {told}"
            );
        }
    }
}

/// Change the one line of the config that starts with `key`.
fn defaultlogin_rewrite(rig: &Rig, key: &str, change: impl Fn(&str) -> String) {
    let config = rig.scratch.join("config");
    let mut text = String::new();
    let mut changed = 0;
    for line in fs::read_to_string(&config).expect("the config").lines() {
        if line.starts_with(key) {
            let new = change(line);
            assert_ne!(new, line, "SETUP: {key}");
            text.push_str(&new);
            changed += 1;
        } else {
            text.push_str(line);
        }
        text.push('\n');
    }
    assert_eq!(changed, 1, "SETUP: one row {key}: {text}");
    fs::write(&config, text).expect("the changed config");
}

/// The owner's consent holds at the choice and is gone before the copy: the row lost the
/// other login, or the chosen profile runs on a third one now. Nothing is stopped or
/// copied, and the journal names the reason once.
#[test]
fn defaultlogin_a_consent_that_ends_after_the_choice_copies_nothing() {
    const GATE: &str = "@auto-reseat-pair";
    let consent = "account_copy = login-a, login-b";
    for (tag, key, from, to) in [
        ("defaultloginrevoked", "account_copy = ", ", login-b", ""),
        ("defaultlogintarget", "fake-claude-b = ", "home-b", "home-c"),
    ] {
        let seat = orchdefault_seat(tag, consent, false);
        let rig = &seat.rig;
        defaultlogin_clients(rig, &["a", "b", "c"]);
        let gate = rig.scratch.join("read-gate");
        fs::create_dir(&gate).expect("the private gate");
        fs::write(gate.join(GATE), "").expect("hold the leg after its choice");
        let mut daemon = Daemon::start_at(rig, tag, &seat.home);
        let mut steps = Stepper::new(&rig.sock, tag);
        steps.ready();
        let tried = steps.step_until(|| !seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty());
        assert!(tried.is_some(), "{tag}: SETUP: no attempt: {}", seat.said());
        let held = || {
            fs::read_to_string(gate.join("trace"))
                .is_ok_and(|trace| trace.lines().any(|line| line == format!("held {GATE}")))
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !held() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(held(), "{tag}: SETUP: no choice: {}", seat.said());
        defaultlogin_rewrite(rig, key, |line| line.replace(from, to));
        fs::remove_file(gate.join(GATE)).expect("release the leg");

        let ended = || {
            [
                ae::autoreseat::HELD_ACTION,
                ae::autoreseat::REFUSED_ACTION,
                ae::autoreseat::FAILED_ACTION,
                ae::autoreseat::DONE_ACTION,
            ]
            .into_iter()
            .flat_map(|action| seat.rows(action))
            .collect::<Vec<_>>()
        };
        let closed = steps.step_until(|| !ended().is_empty());
        assert!(closed.is_some(), "{tag}: no ending: {}", seat.said());
        steps.steps(3);
        let rows = ended();
        let [row] = rows.as_slice() else {
            panic!("{tag}: one ending: {}", seat.said());
        };
        assert!(
            [ae::autoreseat::HELD_ACTION, ae::autoreseat::REFUSED_ACTION]
                .contains(&row.action.as_str())
                && row
                    .summary
                    .as_deref()
                    .is_some_and(|text| text.contains("account_copy")),
            "{tag}: {row:?}"
        );
        assert!(defaultlogin_told(rig).len() <= 1, "{tag}: {}", seat.said());
        assert_eq!(seat.rows(ae::autoreseat::ATTEMPT_ACTION).len(), 1);
        assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
        assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
        assert!(!seat.carried.exists(), "{tag}: a copy in login b");
        assert!(
            !rig.scratch.join("home-c/projects").exists(),
            "{tag}: a copy in login c"
        );
        seat.assert_untyped();
        let _ = daemon.stop();
    }
}

/// The controls of the move, on the same profiles: a written `auto_reseat = off` leaves
/// the orchestrator where it is in silence, a written `all` takes no other model
/// without a map, and a written `auto_reseat_orchestrator = off` tells the owner once,
/// with the command, that the due move stays undone.
#[test]
fn orchdefault_a_written_row_keeps_the_orchestrator_where_it_is() {
    for (tag, rows, mapped, notices) in [
        ("orchdefaultoff", "auto_reseat = off", false, Some(0)),
        ("orchdefaultall", "auto_reseat = all", false, None),
        (
            "orchdefaultstay",
            "auto_reseat_orchestrator = off",
            true,
            Some(1),
        ),
    ] {
        let seat = orchdefault_seat(tag, rows, mapped);
        let rig = &seat.rig;
        let told = || {
            dialog_rows(rig, "chat")
                .into_iter()
                .filter(|row| row.actor == "watchdog" && row.target.is_none())
                .filter_map(|row| row.summary)
                .filter(|text| text.contains("not moved"))
                .collect::<Vec<_>>()
        };
        let mut daemon = Daemon::start_at(rig, tag, &seat.home);
        let mut steps = Stepper::new(&rig.sock, tag);
        steps.ready();
        steps.steps(4);
        assert_eq!(seat.limits().len(), 1, "{tag}: {}", seat.said());
        // What a written `all` says of a seat with no candidate is not this test's.
        if let Some(notices) = notices {
            assert_eq!(told().len(), notices, "{tag}: {}", seat.said());
            let command = format!(
                "ae reseat {} orchestrator --using fake-claude-b",
                rig.session
            );
            assert!(
                told().iter().all(|text| text.contains(&command)),
                "{tag}: {:?}",
                told()
            );
        }
        assert!(
            seat.rows(ae::autoreseat::ATTEMPT_ACTION).is_empty(),
            "{tag}: {}",
            seat.said()
        );
        assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
        assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
        let _ = daemon.stop();
    }
}

// clearkeep, frozen acceptance: a block that the human cleared stays cleared when
// a later watchdog reads the vendor row that was already judged, and a new limit
// still blocks. The journal, the record and `ae quota` are the product's own.

const CLEARKEEP_ACCOUNT: &str =
    include_str!("../fixtures/vendorblock/opencode-copilot-quota-100x30.raw.txt");
const CLEARKEEP_BILLING: &str = include_str!("../fixtures/vendorblock/muse-402.reconstructed.txt");
const CLEARKEEP_ACCOUNT_SCOPE: &str = "provider-github-copilot";
const CLEARKEEP_BILLING_SCOPE: &str = "client-musefix";
const CLEARKEEP_RECEIPT: &str = "vendorblock-written";

/// A rig whose two vendor tools each name a client, so a block has one scope.
fn clearkeep_rig(tag: &str) -> Rig {
    let rig = fixture(tag);
    let tool = |name: &str| rig.scratch.join("tools").join(name);
    fs::copy(tool("claude"), tool("muse")).expect("a muse fake");
    crate::warm::perl(&tool("muse"));
    let path = rig.scratch.join("config");
    let kept = fs::read_to_string(&path)
        .expect("fixture config")
        .lines()
        .filter(|line| !line.starts_with("fake-opencode ="))
        .collect::<Vec<_>>()
        .join("\n");
    let profiles = format!(
        "fake-opencode = \"ocfixture {} --agent build --model github-copilot/gpt-6.1-sol\"\n\
         fake-muse = \"musefix {}\"\nfake-muse2 = \"musetwo {}\"\n\
         [clients]\nocfixture = {}\nmusefix = {}\nmusetwo = {}\n\
         [workspace]\nauto_reseat = off",
        rig.scratch.join("opencode.pl").display(),
        rig.scratch.join("muse.pl").display(),
        rig.scratch.join("muse.pl").display(),
        tool("opencode").display(),
        tool("muse").display(),
        tool("muse").display(),
    );
    let config = kept.replace("[workspace]", &profiles);
    fs::write(path, format!("{config}\n")).expect("two clients");
    rig
}

/// The muse playback. It calls a frame drawn when the pane shows its mark, and
/// its default mark is another vendor's row: the 402 frames hold this header.
fn clearkeep_muse_playback(rig: &Rig) {
    super::autoreseat::prepare_limitstop_playback(rig, "muse", CLEARKEEP_BILLING);
    let script = rig.scratch.join("muse.pl");
    let body = fs::read_to_string(&script).expect("playback harness");
    let marked = body.replace("What do you want to do?", "Muse Code");
    assert_ne!(marked, body, "SETUP: the playback's default mark");
    fs::write(script, marked).expect("the mark of these frames");
}

/// A seat that draws the prepared frame of `tool`.
fn clearkeep_seat(rig: &Rig, slot: &str, name: &str, tool: &str, marker: &str) -> String {
    let (width, height) = if tool == "opencode" {
        ("100", "31")
    } else {
        ("200", "60")
    };
    rig.seat_rows(slot, name, tool, tool);
    let pane = rig.new_pane(slot, name);
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", width, "-y", height])
            .0
    );
    rig.start(&pane, slot, tool);
    wait_dialog_claude_frame(rig, &pane, marker);
    pane
}

/// One watchdog life: its cold first cycle and three more.
fn clearkeep_watch(rig: &Rig, channel: &str) {
    let mut daemon = Daemon::start(rig, channel);
    let mut steps = Stepper::new(&rig.sock, channel);
    steps.ready();
    steps.steps(3);
    let _ = daemon.stop();
}

fn clearkeep_rows(rig: &Rig, action: &str, slot: &str, name: &str) -> Vec<ae::events::Event> {
    dialog_rows(rig, action)
        .into_iter()
        .filter(|row| ae::watchdog::event_is_addressed_to(row, &rig.session, slot, name))
        .collect()
}

/// The limit rows and the block receipts of the seat `scout`.
fn clearkeep_counts(rig: &Rig) -> (usize, usize) {
    (
        clearkeep_rows(rig, "limit", "spawned.0", "scout").len(),
        clearkeep_rows(rig, CLEARKEEP_RECEIPT, "spawned.0", "scout").len(),
    )
}

fn clearkeep_record(rig: &Rig, scope: &str) -> Option<String> {
    fs::read_to_string(rig.scratch.join("vendorblock").join(format!("{scope}.rec"))).ok()
}

/// The human runs `ae quota clear`.
fn clearkeep_clear(rig: &Rig, scope: &str) {
    let out = super::cli::ae()
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .args(["quota", "clear", scope, "-y"])
        .output()
        .expect("ae quota clear");
    assert!(out.status.success(), "{out:?}");
    assert!(clearkeep_record(rig, scope).is_none(), "cleared");
}

fn clearkeep_quota(rig: &Rig) -> String {
    let out = super::cli::ae()
        .current_dir(&rig.scratch)
        .env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .arg("quota")
        .output()
        .expect("ae quota");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).expect("utf-8")
}

/// The block notices drawn for the human so far.
fn clearkeep_told(rig: &Rig) -> usize {
    rig.tmux(&["show-messages"])
        .1
        .lines()
        .filter(|line| {
            line.contains(" message: [ae watchdog] ") && line.contains("hit a vendor account block")
        })
        .count()
}

/// Draw `frame` in the seat's pane while no watchdog looks.
fn clearkeep_redraw(rig: &Rig, pane: &str, frame: &str, marker: &str) {
    let clear = rig.scratch.join("limitstop-clear");
    fs::write(&clear, "").expect("leave the old frame");
    wait_dialog_claude_frame(rig, pane, "Usage restored");
    fs::write(rig.scratch.join("limitstop-frame.txt"), frame).expect("the next frame");
    fs::remove_file(clear).expect("draw it");
    wait_dialog_claude_frame(rig, pane, marker);
}

/// The state that a watchdog leaves when it ends between the limit row and the
/// block: the last receipt of this seat and the record are not there.
fn clearkeep_unwrite(rig: &Rig, slot: &str, name: &str, scope: &str) {
    let journal = rig.dir.join("events.jsonl");
    let text = fs::read_to_string(&journal).expect("the journal");
    let mut lines: Vec<&str> = text.lines().collect();
    let receipt = lines
        .iter()
        .rposition(|line| {
            let row = ae::events::Event::parse_line(line).expect("journal row");
            row.action == CLEARKEEP_RECEIPT
                && ae::watchdog::event_is_addressed_to(&row, &rig.session, slot, name)
        })
        .expect("SETUP: the seat's receipt");
    lines.remove(receipt);
    fs::write(&journal, format!("{}\n", lines.join("\n"))).expect("the journal without it");
    let _ = fs::remove_file(rig.scratch.join("vendorblock").join(format!("{scope}.rec")));
    assert!(clearkeep_record(rig, scope).is_none(), "SETUP: no record");
}

/// Q1a: the row and its receipt are both there, so the clear of the human stands:
/// no record, no second notice, a free scope and no key. A new session start
/// arms the block again (Q2a).
#[test]
fn clearkeep_a_cleared_block_stays_cleared_while_the_old_row_stands() {
    let rig = clearkeep_rig("clearkeepold");
    super::autoreseat::prepare_limitstop_playback(&rig, "opencode", CLEARKEEP_ACCOUNT);
    clearkeep_seat(&rig, "spawned.0", "scout", "opencode", "monthly quota");
    limitseen_viewer(&rig);
    clearkeep_watch(&rig, "clearkeep-old-1");
    let scope = CLEARKEEP_ACCOUNT_SCOPE;
    let command = format!("ae quota clear {scope}");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());
    assert_eq!(clearkeep_told(&rig), 1, "{}", rig.events());
    let blocked = clearkeep_quota(&rig);
    assert!(blocked.contains(&command), "SETUP: {blocked}");

    clearkeep_clear(&rig, scope);
    for channel in ["clearkeep-old-2", "clearkeep-old-3"] {
        clearkeep_watch(&rig, channel);
        assert_eq!(clearkeep_record(&rig, scope), None, "{}", rig.events());
        assert_eq!(clearkeep_told(&rig), 1, "{channel}: {}", rig.events());
        assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());
        let free = clearkeep_quota(&rig);
        assert!(!free.contains(&command), "{channel}: {free}");
    }
    let typed =
        fs::read(rig.scratch.join("limitstop-playback-received")).expect("playback receipt");
    assert!(typed.is_empty(), "{}", String::from_utf8_lossy(&typed));

    let booked = clearkeep_rows(&rig, "limit", "spawned.0", "scout")[0]
        .ts
        .epoch();
    let deadline = Instant::now() + BOUND;
    while ae::time::Timestamp::now().epoch() <= booked {
        assert!(Instant::now() < deadline, "the clock stands still");
        std::thread::sleep(Duration::from_millis(50));
    }
    let started = ae::time::Timestamp::now().epoch();
    let meta = rig.meta();
    assert!(!meta.contains("\nstarted="), "SETUP: one start row");
    fs::write(rig.dir.join("meta"), format!("{meta}started={started}\n"))
        .expect("a new session start");
    clearkeep_watch(&rig, "clearkeep-old-started");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
}

/// Q2a and Q2b: other words are a new limit. The cold watchdog blocks and books
/// one fresh limit row, so the next one compares with it. A difference that the
/// notice comparison ignores books nothing.
#[test]
fn clearkeep_a_changed_row_blocks_once_and_then_stays_cleared() {
    let rig = clearkeep_rig("clearkeepnew");
    clearkeep_muse_playback(&rig);
    let pane = clearkeep_seat(&rig, "spawned.0", "scout", "muse", "Billing Issue");
    let scope = CLEARKEEP_BILLING_SCOPE;
    clearkeep_watch(&rig, "clearkeep-new-1");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());
    clearkeep_clear(&rig, scope);

    let changed = CLEARKEEP_BILLING.replace("Billing Issue", "Card declined");
    assert_ne!(changed, CLEARKEEP_BILLING, "SETUP: other words");
    clearkeep_redraw(&rig, &pane, &changed, "Card declined");
    clearkeep_watch(&rig, "clearkeep-new-2");
    let record = clearkeep_record(&rig, scope);
    assert!(
        record.is_some_and(|text| text.contains("Card declined")),
        "{}",
        rig.events()
    );
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());
    let rows = clearkeep_rows(&rig, "limit", "spawned.0", "scout");
    assert!(
        rows.last()
            .and_then(|row| row.summary.as_deref())
            .is_some_and(|text| text.contains("Card declined")),
        "{rows:?}"
    );

    clearkeep_clear(&rig, scope);
    clearkeep_watch(&rig, "clearkeep-new-3");
    assert_eq!(clearkeep_record(&rig, scope), None, "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());

    let hinted = changed.replace("Card declined", "Card declined\n  /usage-credits");
    clearkeep_redraw(&rig, &pane, &hinted, "/usage-credits");
    let notice = ae::watchdog::limit_notice(&rig.capture(&pane), "muse");
    assert!(
        notice
            .as_deref()
            .is_some_and(|text| text.contains("/usage-credits")),
        "SETUP: the hint is part of the live cell: {notice:?}"
    );
    clearkeep_watch(&rig, "clearkeep-new-4");
    assert_eq!(clearkeep_record(&rig, scope), None, "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());

    // Q1b: the receipt of the first words does not stand for the changed row.
    clearkeep_unwrite(&rig, "spawned.0", "scout", scope);
    clearkeep_watch(&rig, "clearkeep-new-5");
    let record = clearkeep_record(&rig, scope);
    assert!(
        record.is_some_and(|text| text.contains("Card declined")),
        "{}",
        rig.events()
    );
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());
}

/// Q1b: a limit row without its receipt is written again, and the same words
/// append no row. After a journaled relief the next refusal blocks (Q2a), and
/// the receipt of the earlier limit does not stand for it.
#[test]
fn clearkeep_a_limit_row_without_its_receipt_still_blocks() {
    let rig = clearkeep_rig("clearkeepgap");
    super::autoreseat::prepare_limitstop_playback(&rig, "opencode", CLEARKEEP_ACCOUNT);
    let pane = clearkeep_seat(&rig, "spawned.0", "scout", "opencode", "monthly quota");
    let scope = CLEARKEEP_ACCOUNT_SCOPE;
    clearkeep_watch(&rig, "clearkeep-gap-1");
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());

    clearkeep_unwrite(&rig, "spawned.0", "scout", scope);
    clearkeep_watch(&rig, "clearkeep-gap-2");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());

    let clear = rig.scratch.join("limitstop-clear");
    fs::write(&clear, "").expect("the vendor lifts the limit");
    wait_dialog_claude_frame(&rig, &pane, "Usage restored");
    clearkeep_watch(&rig, "clearkeep-gap-relief");
    assert_eq!(
        clearkeep_rows(&rig, "alert-cleared", "spawned.0", "scout").len(),
        1,
        "{}",
        rig.events()
    );
    clearkeep_clear(&rig, scope);
    fs::remove_file(clear).expect("the next limit");
    wait_dialog_claude_frame(&rig, &pane, "monthly quota");
    clearkeep_watch(&rig, "clearkeep-gap-3");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());

    clearkeep_unwrite(&rig, "spawned.0", "scout", scope);
    clearkeep_watch(&rig, "clearkeep-gap-4");
    assert!(clearkeep_record(&rig, scope).is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (2, 2), "{}", rig.events());
}

/// Each seat of one account is judged by its own row and receipt: the old row of
/// the first seat neither writes nor rewrites anything, the limit of the second
/// seat blocks, and its receipt does not stand for the first seat.
#[test]
fn clearkeep_a_second_seat_of_the_account_is_judged_on_its_own() {
    let rig = clearkeep_rig("clearkeeptwo");
    super::autoreseat::prepare_limitstop_playback(&rig, "opencode", CLEARKEEP_ACCOUNT);
    clearkeep_seat(&rig, "spawned.0", "scout", "opencode", "monthly quota");
    let scope = CLEARKEEP_ACCOUNT_SCOPE;
    clearkeep_watch(&rig, "clearkeep-two-1");
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());
    clearkeep_clear(&rig, scope);

    clearkeep_seat(&rig, "spawned.1", "second", "opencode", "monthly quota");
    let second = || {
        (
            clearkeep_rows(&rig, "limit", "spawned.1", "second").len(),
            clearkeep_rows(&rig, CLEARKEEP_RECEIPT, "spawned.1", "second").len(),
        )
    };
    clearkeep_watch(&rig, "clearkeep-two-2");
    let standing = clearkeep_record(&rig, scope);
    assert!(
        standing
            .as_deref()
            .is_some_and(|text| text.lines().any(|line| line == "seat=second")),
        "{standing:?}\n{}",
        rig.events()
    );
    assert_eq!(second(), (1, 1), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());

    clearkeep_watch(&rig, "clearkeep-two-3");
    assert_eq!(clearkeep_record(&rig, scope), standing, "{}", rig.events());
    assert_eq!(second(), (1, 1), "{}", rig.events());

    clearkeep_unwrite(&rig, "spawned.0", "scout", scope);
    clearkeep_watch(&rig, "clearkeep-two-4");
    let rewritten = clearkeep_record(&rig, scope);
    assert!(
        rewritten
            .as_deref()
            .is_some_and(|text| text.lines().any(|line| line == "seat=scout")),
        "{rewritten:?}\n{}",
        rig.events()
    );
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());
    assert_eq!(second(), (1, 1), "{}", rig.events());
}

/// Q2a: a move arms the block. The human moves the seat to another account with
/// `ae reseat` while no watchdog looks, and that account draws the same refusal.
#[test]
fn clearkeep_a_moved_seat_blocks_its_new_account_with_the_same_refusal() {
    let rig = clearkeep_rig("clearkeepmove");
    clearkeep_muse_playback(&rig);
    let pane = clearkeep_seat(&rig, "spawned.0", "scout", "muse", "Billing Issue");
    clearkeep_watch(&rig, "clearkeep-move-1");
    let old = clearkeep_record(&rig, CLEARKEEP_BILLING_SCOPE);
    assert!(old.is_some(), "{}", rig.events());
    assert_eq!(clearkeep_counts(&rig), (1, 1), "{}", rig.events());

    // The old tool is gone before the move, so the move needs no stop proof.
    assert!(
        rig.tmux(&["respawn-pane", "-k", "-t", &pane, "exec /bin/sh"])
            .0
    );
    let shell = crate::support::pane_command(
        |args| rig.tmux(args),
        &pane,
        Instant::now() + BOUND,
        crate::support::is_shell,
    );
    assert!(crate::support::is_shell(&shell), "SETUP: {shell}");
    // The exit code also judges the handoff, which a playback never takes.
    let (_, out, err) = rig.run_top(
        &rig.main_pane,
        &["reseat", &rig.session, "scout", "--using", "fake-muse2"],
    );
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "fake-muse2",
        "{out}{err}"
    );
    assert!(rig.tool_pid(&pane, "muse").is_some(), "{out}{err}");
    wait_dialog_claude_frame(&rig, &pane, "Billing Issue");
    let unwritten = clearkeep_record(&rig, "client-musetwo");
    assert_eq!(unwritten, None, "SETUP: the move itself blocks nothing");

    clearkeep_watch(&rig, "clearkeep-move-2");
    let record = clearkeep_record(&rig, "client-musetwo");
    assert!(
        record.is_some_and(|text| text.lines().any(|line| line == "seat=scout")),
        "{}",
        rig.events()
    );

    clearkeep_clear(&rig, "client-musetwo");
    clearkeep_watch(&rig, "clearkeep-move-3");
    let freed = clearkeep_record(&rig, "client-musetwo");
    assert_eq!(freed, None, "{}", rig.events());
}
