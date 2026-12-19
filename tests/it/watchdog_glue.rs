//! The watchdog PANE, against a real tmux server.
//!
//! The pane execs `ae-core _watchdog-run`, so the question this file answers is
//! the only one that matters: does a session whose pane runs ONLY the core
//! carry out every duty the pane owns?
//!
//! Four arms, one per duty:
//!
//! * a stale pane is NUDGED — the loop's own work, kept here because it is what
//!   the pane exists to do and a refactor that broke it would otherwise be
//!   caught by nothing;
//! * a pane that dropped to a shell is ALERTED;
//! * the branch pair is PUBLISHED on the session — the pane's per-cycle git
//!   read;
//! * the pre-rename reap REFUSES a foreign pane — the ownership guard, driven
//!   against a real server where a pane id genuinely belongs to someone else.
//!
//! The daemon runs on its own thread and is stopped by killing the session it
//! watches, which is its own documented self-termination. Every wait is bounded:
//! a watchdog test that can hang is a suite that can hang.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::watchdog_daemon::{Knobs, run};
use ae::watchdog_glue::{self, KillOutcome, LegacyReap, LegacyScan};

use super::parity::Invocation;
use super::parity::capture::ExitOutcome;
use super::parity::capture::raw;
use super::phase2::{run_tmux, tmux_present};

/// How long any arm waits for the daemon to produce its evidence.
const BUDGET: Duration = Duration::from_secs(20);

/// A scratch dir short enough to hold a socket path — `sun_path` is 104 bytes
/// on macOS and the usual temp dir eats most of it.
fn scratch(tag: &str) -> PathBuf {
    super::cli::OwnedScratch::root("wg", tag).keep()
}

fn server_of(socket: &Path) -> ServerId {
    ServerId::Selected(Selector::Socket(socket.to_path_buf()))
}

fn tmux(socket: &Path, scratch: &Path, words: &[&str]) -> (bool, String) {
    let mut args = ae::tmux::server_args(&server_of(socket));
    args.extend(words.iter().map(|word| (*word).to_owned()));
    run_tmux(&args, scratch)
}

/// Kill the test's private tmux server even when an assertion unwinds before
/// the arm's ordinary teardown reaches its explicit kill.
struct Cleanup {
    socket: PathBuf,
    scratch: PathBuf,
}

impl Cleanup {
    fn new(socket: &Path, scratch: &Path) -> Self {
        Self {
            socket: socket.to_owned(),
            scratch: scratch.to_owned(),
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let out = self.scratch.join("cleanup-out");
        let err = self.scratch.join("cleanup-err");
        let invocation = Invocation::new("tmux")
            .arg("-S")
            .arg(&self.socket)
            .arg("kill-server");
        let _ = raw::run(&invocation, &self.scratch, &out, &err);
        let _ = fs::remove_dir_all(&self.scratch);
    }
}

/// Run one `git -C <dir>` through the parity harness's raw door — the test
/// target's own, because `clippy.toml` confines `Command` to three files and a
/// fourth is a decision, not a fixture detail.
fn git(dir: &Path, scratch: &Path, words: &[&str]) -> bool {
    let mut invocation = Invocation::new("git").arg("-C").arg(dir);
    for word in words {
        invocation = invocation.arg(word);
    }
    let out = scratch.join("git-out");
    let err = scratch.join("git-err");
    raw::run(&invocation, scratch, &out, &err)
        .is_ok_and(|status| matches!(status.outcome(), ExitOutcome::Code(0)))
}

fn kill_server(socket: &Path, scratch: &Path) {
    let _ = tmux(socket, scratch, &["kill-server"]);
}

fn require_tmux(scratch: &Path) {
    if !tmux_present(scratch) {
        let _ = fs::remove_dir_all(scratch);
        panic!(
            "tmux is not runnable here, so the watchdog pane's real-server arms cannot be \
             proven; install tmux or run this suite where one exists"
        );
    }
}

/// A session meta dir naming `socket` as its server, with a `send` helper that
/// records what it was asked to deliver and succeeds.
fn plant(root: &Path, session: &str, socket: &Path, work_dir: Option<&Path>) -> PathBuf {
    let meta_dir = root.join("sessions").join(session);
    assert!(fs::create_dir_all(&meta_dir).is_ok(), "a session meta dir");
    let mut meta = format!(
        "mode=local\nsession={session}\ntmux_server_kind=socket\ntmux_server={}\n\
         seat.main=lead\nprofile.main=cl\nagent_bin.main=claude\n",
        socket.display()
    );
    if let Some(work_dir) = work_dir {
        use std::fmt::Write as _;
        let _ = writeln!(meta, "work_dir={}", work_dir.display());
    }
    assert!(fs::write(meta_dir.join("meta"), meta).is_ok(), "the record");
    let send = meta_dir.join("send");
    assert!(
        fs::write(
            &send,
            "#!/bin/sh\nprintf '%s %s %s %s\\n' \"${AE_SENDER_OVERRIDE:-none}\" \"${_AE_EVENT_ACTION:-none}\" \"$1\" \"$2\" >> \"$(dirname \"$0\")/delivered\"\nexit 0\n",
        )
        .is_ok(),
        "the send helper"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).is_ok(),
            "the send helper must be executable"
        );
        crate::warm::script(&send);
    }
    meta_dir
}

/// Knobs that make one real cycle answer the question, not one real minute.
fn quick() -> Knobs {
    Knobs {
        interval_secs: 1,
        stale_secs: 0,
        max_nudges: 2,
        quiet_beat_ms: 10,
        // A supervise is a real revive attempt now, so zero keeps every other
        // arm's fixture out of the Telegram lifecycle entirely.
        tg_supervise_secs: 0,
        ..Knobs::default()
    }
}

/// Run the daemon on its own thread until `done` holds or the budget runs out,
/// then stop it the way its own docs say it stops: by killing the session.
fn watch_until(
    meta_dir: &Path,
    socket: &Path,
    scratch: &Path,
    session: &str,
    done: impl Fn() -> bool,
) -> bool {
    watch_until_budget(meta_dir, socket, scratch, session, BUDGET, done)
}

/// [`watch_until`] with a caller-chosen budget; only arms whose evidence needs
/// more than [`BUDGET`] pass anything else.
fn watch_until_budget(
    meta_dir: &Path,
    socket: &Path,
    scratch: &Path,
    session: &str,
    budget: Duration,
    done: impl Fn() -> bool,
) -> bool {
    let meta_dir = meta_dir.to_path_buf();
    let daemon = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(&meta_dir, quick(), &mut out, &mut err);
        (code, String::from_utf8_lossy(&out).into_owned())
    });
    let deadline = Instant::now() + budget;
    let mut satisfied = false;
    while Instant::now() < deadline {
        if done() {
            satisfied = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = tmux(socket, scratch, &["kill-session", "-t", session]);
    let joined = daemon.join();
    assert!(joined.is_ok(), "the daemon thread must not panic");
    if let Ok((_, banner)) = joined {
        assert!(
            banner.contains("ae watchdog — session:"),
            "the pane prints its own banner: {banner}"
        );
    }
    satisfied
}

fn spawn_watchdog(
    meta_dir: &Path,
    home: &Path,
    stdout: &Path,
    stderr: &Path,
    interval: &str,
) -> Option<super::cli::OwnedChild> {
    let stdout = fs::File::create(stdout).ok()?;
    let stderr = fs::File::create(stderr).ok()?;
    super::cli::ae()
        .arg("_watchdog-run")
        .arg(meta_dir)
        .args([
            "--interval",
            interval,
            "--quiet-beat-ms",
            "10",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", home)
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .ok()
}

fn stop_watchdog(child: &mut super::cli::OwnedChild, socket: &Path, scratch: &Path, session: &str) {
    let _ = tmux(socket, scratch, &["kill-session", "-t", session]);
    // This arm exercises the ticker, not the daemon's once-per-minute
    // self-termination. Stop its dedicated child directly so teardown does not
    // inherit the deliberately long verdict interval.
    let _ = child.kill();
    let _ = child.wait();
}

fn stamp_agent(socket: &Path, scratch: &Path, session: &str) {
    for (option, value) in [("@ae_agent", "lead"), ("@ae_slot", "main")] {
        assert!(
            tmux(
                socket,
                scratch,
                &["set-option", "-p", "-t", session, option, value]
            )
            .0
        );
    }
}

fn events(meta_dir: &Path) -> String {
    fs::read_to_string(meta_dir.join("events.jsonl")).unwrap_or_default()
}

fn write_claude_quota(path: &Path, used: u8, observed_at: i64) {
    let reset = ae::time::Timestamp::from_epoch(observed_at + 7_200);
    let cache = format!(
        "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{},\"utilization\":{{\"limits\":[{{\"kind\":\"session\",\"group\":\"session\",\"percent\":{used},\"resets_at\":\"{reset}\",\"scope\":null}}]}}}}}}\n",
        observed_at * 1_000,
    );
    assert!(fs::write(path, cache).is_ok(), "a Claude quota cache");
}

fn next_observed_at(after: i64) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let now = ae::time::Timestamp::now().epoch();
        if now > after {
            return now;
        }
        assert!(Instant::now() < deadline, "wall clock did not advance");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_advisories(delivered: &Path, expected: usize) {
    let deadline = Instant::now() + BUDGET;
    while Instant::now() < deadline
        && fs::read_to_string(delivered)
            .unwrap_or_default()
            .matches("quota-advisory")
            .count()
            < expected
    {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_changing_cache_emits_each_expected_quota_advisory_once() {
    let scratch = scratch("quota");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    assert!(
        fs::write(
            root.join("config"),
            "[profiles]\ncl = claude\n[workspace]\nquota = off\n"
        )
        .is_ok(),
        "a quota config that disagrees with the pin"
    );
    let meta_dir = plant(&root, "quota", &socket, None);
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!("{meta}quota_every_secs=1\nquota=on\n")
        )
        .is_ok(),
        "the persisted quota cadence and a pin that wins over the config"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "quota", "exec cat"]
        )
        .0,
        "the watched session"
    );
    stamp_agent(&socket, &scratch, "quota");

    let now = ae::time::Timestamp::now().epoch();
    let cache = tool_home.join(".claude.json");
    write_claude_quota(&cache, 79, now);
    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let stdout = fs::File::create(&daemon_out).expect("a stdout sink");
    let stderr = fs::File::create(&daemon_err).expect("a stderr sink");
    let spawned = super::cli::ae()
        .arg("_watchdog-run")
        .arg(&meta_dir)
        .args([
            "--interval",
            "1",
            "--quota-every-secs",
            "999",
            "--stale-secs",
            "999999",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &tool_home)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .stdout(stdout)
        .stderr(stderr)
        .spawn();
    let mut child = spawned.expect("the ae binary should spawn");

    let baseline_deadline = Instant::now() + BUDGET;
    while Instant::now() < baseline_deadline && !meta_dir.join(".watchdog.pid").is_file() {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1_100));
    assert!(
        fs::read_to_string(meta_dir.join("delivered"))
            .unwrap_or_default()
            .is_empty(),
        "the first quota sample is silent"
    );

    let low_at = next_observed_at(now);
    write_claude_quota(&cache, 80, low_at);
    let delivered = meta_dir.join("delivered");
    wait_for_advisories(&delivered, 1);
    write_claude_quota(&cache, 95, next_observed_at(low_at));
    wait_for_advisories(&delivered, 2);

    stop_watchdog(&mut child, &socket, &scratch, "quota");
    let receipt = fs::read_to_string(&delivered).unwrap_or_default();
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    let advisories: Vec<&str> = receipt
        .lines()
        .filter(|line| line.starts_with("watchdog quota-advisory lead "))
        .collect();
    assert_eq!(
        advisories.len(),
        2,
        "receipt: {receipt}\nstderr: {diagnostics}"
    );
    assert!(advisories[0].contains("80% (low,"), "{}", advisories[0]);
    assert!(
        advisories[1].contains("95% (critical,"),
        "{}",
        advisories[1]
    );
}

/// Replace the planted send helper with one that REFUSES the first checkpoint
/// ask before submit, exactly as a busy pane's deferral ends, and accepts
/// everything after it.
///
/// The refusal is the helper's own proven pre-submit marker — the one thing
/// that makes a watchdog notice retryable. Every call is still recorded, so the
/// receipt shows the refused attempt and the delivery that followed it.
fn send_helper_refusing_the_first_ask(meta_dir: &Path) {
    let send = meta_dir.join("send");
    // Truncating in place would write THROUGH whatever sits at that path;
    // remove first, as everything else in this tree does.
    let _ = fs::remove_file(&send);
    assert!(
        fs::write(
            &send,
            "#!/bin/sh\ndir=\"$(dirname \"$0\")\"\n\
             printf '%s %s %s %s ref=%s\\n' \"${AE_SENDER_OVERRIDE:-none}\" \"${_AE_EVENT_ACTION:-none}\" \"$1\" \"$2\" \"${_AE_EVENT_REF:-none}\" >> \"$dir/delivered\"\n\
             if [ \"${_AE_EVENT_ACTION:-none}\" = \"quota-checkpoint\" ] && [ ! -f \"$dir/ask-refused\" ]; then\n\
             \t: > \"$dir/ask-refused\"\n\
             \techo 'ae-send: retryable-before-submit'\n\
             \texit 1\n\
             fi\nexit 0\n",
        )
        .is_ok(),
        "the refusing send helper"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).is_ok(),
            "the send helper must be executable"
        );
        crate::warm::script(&send);
    }
}

/// Every checkpoint-ask line the receipt carries, in delivery order.
fn checkpoint_lines(delivered: &Path) -> Vec<String> {
    fs::read_to_string(delivered)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with("watchdog quota-checkpoint lead "))
        .map(str::to_owned)
        .collect()
}

/// A seat entering the quota-Low band is asked to checkpoint exactly once, and
/// a deferral that refuses the ask before submit costs the seat nothing.
///
/// This is the whole path end to end — the real cache, the real identity join,
/// the real delivery helper — because every other pin of this slice stops at
/// the booking. It plants the full identity (`config_home` plus `agent_bin`)
/// and a stamped, slotted, non-shell pane, which is exactly what the fan-out
/// requires; a fixture missing any of those would prove nothing.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real fixture told once: plant, enter the band, be refused, be \
              retried, then go deeper and stay silent"
)]
fn a_seat_entering_the_quota_low_band_is_asked_to_checkpoint_exactly_once() {
    let scratch = scratch("ckpt-ask");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    let config = root.join("config");
    assert!(
        fs::write(
            &config,
            "[profiles]\ncl = claude\n[workspace]\nquota = on\n"
        )
        .is_ok(),
        "a quota-aware config"
    );
    let meta_dir = plant(&root, "ckpt-ask", &socket, None);
    send_helper_refusing_the_first_ask(&meta_dir);
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    let canonical_home = std::fs::canonicalize(&tool_home).expect("canonical tool home");
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!(
                "{meta}quota_every_secs=1\nquota=on\nconfig_home.main={}\n\
                 harness_session.main=11111111-1111-4111-8111-111111111111\n",
                canonical_home.display()
            )
        )
        .is_ok(),
        "the cadence plus the recorded config home that makes the seat a \
         PROVEN member of this client scope"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            // `exec`: without it dash (the test door's SHELL=/bin/sh on Linux)
            // keeps its `sh -c` wrapper as the pane's foreground, and the
            // pane would read as a shell instead of a listening seat.
            &["new-session", "-d", "-s", "ckpt-ask", "exec cat"]
        )
        .0,
        "the watched session"
    );
    // A slotted, named pane running something that is NOT a shell: the ask is
    // only ever sent to a seat ae can see is listening.
    stamp_agent(&socket, &scratch, "ckpt-ask");

    let now = ae::time::Timestamp::now().epoch();
    let cache = tool_home.join(".claude.json");
    write_claude_quota(&cache, 70, now);
    let trace = scratch.join("quota-trace.log");
    let mut offset = 0;
    let mut child = spawn_quota_daemon(&meta_dir, &tool_home, &root, &config, &scratch, &trace);
    let pid_deadline = Instant::now() + BUDGET;
    while Instant::now() < pid_deadline && !meta_dir.join(".watchdog.pid").is_file() {
        std::thread::sleep(Duration::from_millis(50));
    }
    await_quota_trace(&trace, &mut offset, "70", false);
    let delivered = meta_dir.join("delivered");
    assert!(
        checkpoint_lines(&delivered).is_empty(),
        "headroom asks nobody: {:?}",
        fs::read_to_string(&delivered)
    );

    // ENTER the band. The first attempt is refused before submit, so the
    // watchdog must come back for it.
    let low_at = next_observed_at(now);
    write_claude_quota(&cache, 85, low_at);
    let settle = Instant::now() + BUDGET;
    while Instant::now() < settle && checkpoint_lines(&delivered).len() < 2 {
        std::thread::sleep(Duration::from_millis(50));
    }
    let after_retry = checkpoint_lines(&delivered);
    assert_eq!(
        after_retry.len(),
        2,
        "one refused attempt, then one delivery: {after_retry:?}"
    );
    assert!(
        meta_dir.join("ask-refused").is_file(),
        "the first attempt really was refused before submit"
    );

    // Move DEEPER into the band. That is not a new entry, so it asks nothing,
    // and the delivered ask is never repeated.
    let critical_at = next_observed_at(low_at);
    write_claude_quota(&cache, 97, critical_at);
    await_quota_trace(&trace, &mut offset, "97", false);
    // Give the cadence several further passes to repeat itself if it is going
    // to; the advisory that DOES fire here is the proof they ran.
    let advisories = meta_dir.join("delivered");
    wait_for_advisories(&advisories, 1);
    std::thread::sleep(Duration::from_millis(1_500));

    stop_watchdog(&mut child, &socket, &scratch, "ckpt-ask");
    let receipt = fs::read_to_string(&delivered).unwrap_or_default();
    let diagnostics = fs::read_to_string(scratch.join("daemon-err")).unwrap_or_default();
    let asks = checkpoint_lines(&delivered);
    assert_eq!(
        asks.len(),
        2,
        "low to critical is no second entry, and a delivered ask never \
         repeats\nreceipt: {receipt}\nstderr: {diagnostics}"
    );
    assert!(
        asks[1].contains("85%") && asks[1].contains("low"),
        "the ask quotes the reading that decided the level: {}",
        asks[1]
    );
    assert!(
        asks[1].contains("memo add --topic"),
        "and names the exact command that answers it: {}",
        asks[1]
    );
    // The delivery carries its receipt, which the real helper journals on the
    // quota-checkpoint event it writes for a delivered or unconfirmed paste.
    let receipt_ref = asks[1].rsplit_once(" ref=").map(|(_, reference)| reference);
    assert!(
        receipt_ref
            .is_some_and(|reference| reference.len() == 26 && reference.starts_with("quota-ask-")),
        "the ask carries its receipt: {}",
        asks[1]
    );
    // The ADVISORY recipients did not widen: the lead pair still owns that
    // notice, and the two notices stayed separate actions throughout.
    assert!(
        receipt
            .lines()
            .any(|line| line.starts_with("watchdog quota-advisory lead ")),
        "the advisory still fired on its own transition: {receipt}"
    );
}

/// Spawn a production `_watchdog-run` child over `meta_dir` with hermetic
/// `HOME`/`AE_HOME`/`CONFIG_FILE`, paced for tests: one-second verdict cycles.
/// The daemon also gets `AE_TEST_QUOTA_TRACE`: every due pass appends one
/// attestation line to `trace` (see `await_quota_trace`).
fn spawn_quota_daemon(
    meta_dir: &Path,
    tool_home: &Path,
    root: &Path,
    config: &Path,
    scratch: &Path,
    trace: &Path,
) -> super::cli::OwnedChild {
    let stdout =
        fs::File::create(scratch.join("daemon-out")).unwrap_or_else(|why| panic!("stdout: {why}"));
    let stderr =
        fs::File::create(scratch.join("daemon-err")).unwrap_or_else(|why| panic!("stderr: {why}"));
    super::cli::ae()
        .arg("_watchdog-run")
        .arg(meta_dir)
        .args([
            "--interval",
            "1",
            "--stale-secs",
            "999999",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", tool_home)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("AE_TEST_QUOTA_TRACE", trace)
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap_or_else(|why| panic!("the ae binary should spawn: {why}"))
}

/// Wait for a NEW trace line that either attests the daemon observed `value`
/// (`observed max=<value>`) or — when `accept_skip` — proves an unaware due
/// pass flowed (`skipped`), ignoring stale attestations of older values.
/// `offset` tracks consumed lines so each phase only sees lines written after
/// it. Bounded by BUDGET: a daemon that stops cycling fails here instead of
/// hanging the suite.
///
/// The two acceptances are the two worlds, and that is what makes phases
/// deterministic: production-unaware passes only emit `skipped`, so awaiting
/// an attestation would hang; a guard-deleted daemon only emits `observed`,
/// and returning solely on the attested value forces the transition that
/// must then have booked. Either return makes the assertion that follows it
/// hold under any interleaving — and since the observed line is the LAST
/// thing a refresh does, past delivery, an attested value also proves the
/// receipt already reflects it.
fn await_quota_trace(trace: &Path, offset: &mut usize, value: &str, accept_skip: bool) {
    let wanted = format!("observed max={value}");
    let deadline = Instant::now() + BUDGET;
    loop {
        let log = fs::read_to_string(trace).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        for line in &lines[*offset..] {
            if line.contains(&wanted) || (accept_skip && line.contains("skipped")) {
                *offset = lines.len();
                return;
            }
        }
        *offset = lines.len();
        assert!(
            Instant::now() < deadline,
            "no trace attesting {value} (AE_TEST_QUOTA_TRACE={})",
            trace.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The production `_watchdog-run` wiring under a pinned `quota=off`: the
/// daemon performs no quota read (no advisory is ever booked across an
/// escalation that books when aware). Each escalation phase stands on a trace
/// attestation, so the defeating edits red independent of scheduling:
/// deleting the no-scan guard books advisories.
#[test]
fn an_unaware_daemon_reads_no_quota() {
    let scratch = scratch("quota-off");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    let config = root.join("config");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    assert!(
        fs::write(&config, "[profiles]\ncl = claude\n").is_ok(),
        "a quota config"
    );
    let meta_dir = plant(&root, "quota-off", &socket, None);
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!("{meta}quota_every_secs=1\nquota=off\n")
        )
        .is_ok(),
        "the persisted cadence and the pinned unawareness"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "quota-off", "exec cat"]
        )
        .0,
        "the watched session"
    );
    stamp_agent(&socket, &scratch, "quota-off");

    let now = ae::time::Timestamp::now().epoch();
    let cache = tool_home.join(".claude.json");
    write_claude_quota(&cache, 79, now);
    let trace = scratch.join("quota-trace.log");
    let mut offset = 0;
    let mut child = spawn_quota_daemon(&meta_dir, &tool_home, &root, &config, &scratch, &trace);

    let pid_deadline = Instant::now() + BUDGET;
    while Instant::now() < pid_deadline && !meta_dir.join(".watchdog.pid").is_file() {
        std::thread::sleep(Duration::from_millis(50));
    }
    // 79 is the only value ever written: attesting it settles the baseline
    // for a daemon that observes, while production flows past on `skipped`.
    await_quota_trace(&trace, &mut offset, "79", true);

    // 79→95 is a critical transition: it books when aware, nothing while
    // unaware, and the attestation proves the pass saw 95 before asserting.
    write_claude_quota(&cache, 95, next_observed_at(now));
    await_quota_trace(&trace, &mut offset, "95", true);
    let receipt = fs::read_to_string(meta_dir.join("delivered")).unwrap_or_default();
    assert!(
        !receipt.contains("quota-advisory"),
        "unaware booked an advisory: {receipt}"
    );
    // The guard itself, independent of booking: while unaware NO due pass
    // may even observe, so no `observed` line may ever appear. Deleting the
    // no-scan guard is invisible to the booking assertion above (the
    // per-cycle clear keeps every observation first-sight-silent) but reds
    // here under every interleaving — any refresh leaves a line.
    assert!(
        !fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .any(|line| line.contains("observed")),
        "unaware performed a quota read"
    );

    // The pin ignores a config flip: live config on changes nothing.
    assert!(
        fs::write(
            &config,
            "[profiles]\ncl = claude\n[workspace]\nquota = on\n"
        )
        .is_ok(),
        "the flipped config"
    );
    write_claude_quota(&cache, 96, next_observed_at(now + 1));
    await_quota_trace(&trace, &mut offset, "96", true);
    let receipt = fs::read_to_string(meta_dir.join("delivered")).unwrap_or_default();
    assert!(
        !receipt.contains("quota-advisory"),
        "a pinned-off session followed a config flip: {receipt}"
    );
    assert!(
        !fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .any(|line| line.contains("observed")),
        "a pinned-off session read quota after a config flip"
    );
    stop_watchdog(&mut child, &socket, &scratch, "quota-off");
}

/// An UNPINNED session follows the live config in both directions within one
/// cycle: off stays silent, on books, off stays silent again. Every phase
/// stands on a trace attestation, so each assertion follows a due pass that
/// ran after its write — no fixed sleep decides anything.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one private-tmux flip story: three config phases plus the throttle leak phase"
)]
fn an_unpinned_daemon_follows_live_config_flips_both_directions() {
    let scratch = scratch("quota-flips");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    let config = root.join("config");
    let write_config = |quota: &str| {
        assert!(
            fs::write(
                &config,
                format!("[profiles]\ncl = claude\n[workspace]\nquota = {quota}\n")
            )
            .is_ok(),
            "the flipped config"
        );
    };
    write_config("off");
    // No `quota` row in meta: a pre-knob session with nothing to hold stable.
    // A RECORDED config home so the seat is a proven identity: without it the
    // throttle line below could never render, with or without held state, and
    // the phase would prove nothing.
    let meta_dir = plant(&root, "quota-flips", &socket, None);
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    assert!(
        !meta.contains("quota="),
        "the flips case starts unpinned: {meta}"
    );
    let canonical_home = std::fs::canonicalize(&tool_home).expect("canonical tool home");
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!(
                "{meta}quota_every_secs=1\nconfig_home.main={}\n",
                canonical_home.display()
            )
        )
        .is_ok(),
        "the persisted cadence plus a proven seat identity"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            // `exec`: without it dash keeps its `sh -c` wrapper as the pane's
            // foreground on Linux, and the pane would read as a dead shell.
            &["new-session", "-d", "-s", "quota-flips", "exec cat"]
        )
        .0,
        "the watched session"
    );
    stamp_agent(&socket, &scratch, "quota-flips");

    let now = ae::time::Timestamp::now().epoch();
    let cache = tool_home.join(".claude.json");
    write_claude_quota(&cache, 79, now);
    let trace = scratch.join("quota-trace.log");
    let mut offset = 0;
    let mut child = spawn_quota_daemon(&meta_dir, &tool_home, &root, &config, &scratch, &trace);
    let pid_deadline = Instant::now() + BUDGET;
    while Instant::now() < pid_deadline && !meta_dir.join(".watchdog.pid").is_file() {
        std::thread::sleep(Duration::from_millis(50));
    }
    // 79 is the only value ever written: the first attestation settles it.
    await_quota_trace(&trace, &mut offset, "79", true);

    // OFF: 79→95 books nothing.
    let at_95 = next_observed_at(now);
    write_claude_quota(&cache, 95, at_95);
    await_quota_trace(&trace, &mut offset, "95", true);
    let delivered = || fs::read_to_string(meta_dir.join("delivered")).unwrap_or_default();
    assert!(
        !delivered().contains("quota-advisory"),
        "unpinned off booked: {}",
        delivered()
    );

    // Flip ON, then prove the new mode before relying on it: only an
    // attested observation (never a stale pre-flip `skipped`) advances us.
    // 95 is then the first aware sight (silent baseline), so step down and
    // back up to force transitions that must book.
    write_config("on");
    await_quota_trace(&trace, &mut offset, "95", false);
    let at_70 = next_observed_at(at_95);
    write_claude_quota(&cache, 70, at_70);
    await_quota_trace(&trace, &mut offset, "70", false);
    let at_96 = next_observed_at(at_70);
    write_claude_quota(&cache, 96, at_96);
    await_quota_trace(&trace, &mut offset, "96", false);
    let booked = delivered().matches("quota-advisory").count();
    assert!(
        booked >= 1,
        "unpinned on booked nothing after the flip: {}",
        delivered()
    );

    // Flip OFF again and prove the mode the same way: only a fresh `skipped`
    // advances us. New transitions then book nothing more.
    write_config("off");
    await_quota_trace(&trace, &mut offset, "96", true);
    let at_71 = next_observed_at(at_96);
    write_claude_quota(&cache, 71, at_71);
    await_quota_trace(&trace, &mut offset, "71", true);
    let at_97 = next_observed_at(at_71);
    write_claude_quota(&cache, 97, at_97);
    await_quota_trace(&trace, &mut offset, "97", true);
    assert_eq!(
        delivered().matches("quota-advisory").count(),
        booked,
        "unpinned off booked after flipping back: {}",
        delivered()
    );

    // Still OFF, then THROTTLE: the aware phase held a critical observation,
    // but the flip drops it every cycle, so the throttle message carries no
    // quota row. Deleting the clear injects the held line here instead.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "send-keys",
                "-t",
                "quota-flips",
                "⏺ API Error: Server is temporarily limiting requests (not your usage limit)",
                "Enter"
            ]
        )
        .0,
        "the pane shows throttling"
    );
    let throttle_deadline = Instant::now() + BUDGET;
    let throttled = loop {
        let log = fs::read_to_string(meta_dir.join("events.jsonl")).unwrap_or_default();
        // A complete line only: event lines end in `}` before their newline,
        // so a torn append cannot satisfy this while its summary is still
        // arriving.
        if let Some(line) = log.lines().find(|line| {
            line.contains("\"action\":\"throttled\"") && line.trim_end().ends_with('}')
        }) {
            break line.to_owned();
        }
        assert!(
            Instant::now() < throttle_deadline,
            "no throttled event emitted"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        !throttled.contains("quota:"),
        "a held quota row leaked into the throttle message: {throttled}"
    );
    stop_watchdog(&mut child, &socket, &scratch, "quota-flips");
}

#[test]
fn leaving_the_usage_limit_runs_exactly_one_quota_pass() {
    // The cadence is OFF: every `observed` line is the recovery pass. The
    // phrase is typed as claude draws it, on its own `  ⎿` notice row.
    const PHRASE: &str = "  ⎿  You've hit your 5-hour limit";
    let scratch = scratch("limit");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    let config = root.join("config");
    let write_config = |quota: &str| {
        let body = format!("[profiles]\ncl = claude\n[workspace]\nquota = {quota}\n");
        assert!(fs::write(&config, body).is_ok(), "the config");
    };
    write_config("on");
    let meta_dir = plant(&root, "limit", &socket, None);
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    assert!(
        fs::write(meta_dir.join("meta"), format!("{meta}quota_every_secs=0\n")).is_ok(),
        "a disabled cadence"
    );
    let send = |words: &[&str]| assert!(tmux(&socket, &scratch, words).0, "tmux {words:?}");
    // `exec`: without it dash keeps its `sh -c` wrapper as the pane's
    // foreground on Linux, and the pane would read as a dead shell.
    send(&["new-session", "-d", "-s", "limit", "exec cat"]);
    stamp_agent(&socket, &scratch, "limit");
    let await_event = |needle: &str, want: usize| {
        let deadline = Instant::now() + BUDGET;
        while events(&meta_dir).matches(needle).count() < want {
            assert!(Instant::now() < deadline, "no {needle}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let now = ae::time::Timestamp::now().epoch();
    let cache = tool_home.join(".claude.json");
    write_claude_quota(&cache, 79, now);
    let trace = scratch.join("quota-trace.log");
    let observed_lines = || {
        fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("observed"))
            .count()
    };
    let mut child = spawn_quota_daemon(&meta_dir, &tool_home, &root, &config, &scratch, &trace);
    let pid_deadline = Instant::now() + BUDGET;
    while Instant::now() < pid_deadline && !meta_dir.join(".watchdog.pid").is_file() {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1_200));
    assert_eq!(observed_lines(), 0, "a zero cadence read quota");

    // The vendor's own usage limit reaches the pane: one durable `limit` event.
    send(&["send-keys", "-t", "limit", PHRASE, "Enter"]);
    await_event("\"action\":\"limit\"", 1);
    // The phrase floods past the 40-line capture window; ONE pass re-reads.
    send(&["send-keys", "-t", "limit", "-N", "80", "Enter"]);
    write_claude_quota(&cache, 60, next_observed_at(now));
    let mut offset = 0;
    await_quota_trace(&trace, &mut offset, "60", false);
    await_event("\"action\":\"alert-cleared\"", 1);
    // Consecutive clear cycles: three more cycles, still ONE pass.
    std::thread::sleep(Duration::from_millis(3_200));
    assert_eq!(observed_lines(), 1, "one pass per release, not per cycle");

    // `quota = off` runs none, though the verdict still reads and releases.
    write_config("off");
    send(&["send-keys", "-t", "limit", PHRASE, "Enter"]);
    await_event("\"action\":\"limit\"", 2);
    send(&["send-keys", "-t", "limit", "-N", "80", "Enter"]);
    write_claude_quota(&cache, 61, next_observed_at(now + 1));
    std::thread::sleep(Duration::from_millis(3_200));
    assert_eq!(observed_lines(), 1, "quota = off ran a pass");
    stop_watchdog(&mut child, &socket, &scratch, "limit");
}

/// How long the nudge arm waits for its evidence. Daemon startup plus the
/// seed-then-nudge cycles can outlast the file-wide [`BUDGET`] when another
/// test lane runs beside this one, so this arm alone waits twice as long.
const NUDGE_BUDGET: Duration = Duration::from_secs(40);

#[test]
fn a_stale_pane_is_nudged_by_a_pane_running_only_the_core() {
    // THE CUT'S HEADLINE.
    let scratch = scratch("nudge");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "nudged", &socket, None);

    assert!(
        tmux(
            &socket,
            &scratch,
            // `exec`: without it dash keeps its `sh -c` wrapper as the pane's
            // foreground on Linux, and the pane would read as a dead shell.
            &["new-session", "-d", "-s", "nudged", "exec cat"]
        )
        .0,
        "the watched session"
    );
    // `cat` holds a static pane, which is what "unchanged hash" needs.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", "nudged", "@ae_agent", "lead"]
        )
        .0
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", "nudged", "@ae_slot", "main"]
        )
        .0
    );

    let delivered = meta_dir.join("delivered");
    let reached = watch_until_budget(&meta_dir, &socket, &scratch, "nudged", NUDGE_BUDGET, || {
        fs::read_to_string(&delivered).is_ok_and(|text| text.contains("lead"))
    });
    let receipt = fs::read_to_string(&delivered).unwrap_or_default();
    kill_server(&socket, &scratch);
    assert!(reached, "the nudge must be delivered within the budget");
    // The EVENT is the send helper's to write — the daemon hands it the actor
    // and the action, and this fixture records what it was handed.
    assert!(
        receipt.starts_with("watchdog nudge lead"),
        "the nudge arrives as the watchdog's, tagged as a nudge: {receipt:?}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end observed-state story")]
fn an_idle_frame_is_observed_without_overwriting_the_declared_list_state() {
    use std::fmt::Write as _;

    let scratch = scratch("observed-idle");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok(), "the work dir");
    let meta_dir = plant(&root, "observed", &socket, Some(&project));
    let mut meta = fs::read_to_string(meta_dir.join("meta"))
        .expect("the planted meta")
        .replace("agent_bin.main=claude", "agent_bin.main=codex");
    let _ = write!(
        meta,
        "schema=2\norigin={}\nlayout=vertical\nquota_every_secs=0\n",
        project.display()
    );
    assert!(
        fs::write(meta_dir.join("meta"), meta).is_ok(),
        "complete meta"
    );
    assert!(
        fs::write(
            meta_dir.join("events.jsonl"),
            concat!(
                r#"{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"state","ref":"blocked","summary":"fixture declaration"}"#,
                "\n"
            )
        )
        .is_ok(),
        "the declaration"
    );

    let fake = scratch.join("codex");
    assert!(
        fs::write(
            &fake,
            concat!(
                "#!/usr/bin/perl\n",
                "use strict; use warnings; binmode(STDOUT, ':utf8'); $| = 1;\n",
                "print qq{[redacted]\\n\\n\\x{203a} Ask Codex to do anything\\n\\n  gpt-5.6-sol xhigh ",
                "\\x{b7} /tmp/project\\n};\n",
                "sleep 120;\n"
            )
        )
        .is_ok(),
        "the fixture harness"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).is_ok(),
            "the fixture harness is executable"
        );
        crate::warm::script(&fake);
    }
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "new-session",
                "-d",
                "-x",
                "112",
                "-y",
                "40",
                "-s",
                "observed",
                &fake.display().to_string(),
            ]
        )
        .0,
        "the watched session"
    );
    stamp_agent(&socket, &scratch, "observed");
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-environment",
                "-t",
                "observed",
                "AE_HOME",
                &root.display().to_string(),
            ]
        )
        .0,
        "the session ownership stamp"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-environment", "-t", "observed", "AE_SESSION", "1"]
        )
        .0,
        "the session marker"
    );

    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let mut child = spawn_watchdog(&meta_dir, &root, &daemon_out, &daemon_err, "1")
        .expect("the watchdog binary should spawn");
    let deadline = Instant::now() + BUDGET;
    let mut observed = String::new();
    while Instant::now() < deadline {
        observed = tmux(
            &socket,
            &scratch,
            &["show-options", "-pv", "-t", "observed", "@ae_observed"],
        )
        .1
        .trim()
        .to_owned();
        if observed.starts_with("idle") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let list = super::cli::ae()
        .args(["list", "--all", "--json"])
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &socket)
        .output();
    stop_watchdog(&mut child, &socket, &scratch, "observed");
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    let list = list.expect("ae list should run");
    let stdout = String::from_utf8_lossy(&list.stdout);
    let stderr = String::from_utf8_lossy(&list.stderr);

    assert!(
        observed.starts_with("idle"),
        "observed={observed:?}\n{diagnostics}"
    );
    assert!(list.status.success(), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains(r#""observed":"idle""#), "{stdout}");
    assert!(
        stdout.contains(r#""state":"blocked""#),
        "the frame observation overwrote the declaration: {stdout}"
    );
}

#[test]
fn a_pane_that_dropped_to_a_shell_is_alerted_once() {
    let scratch = scratch("dead");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "died", &socket, None);

    // The pane's foreground command is a shell and no descendant is named
    // `claude` (the roster's `agent_bin.main`) — the dead check exactly.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "died", "sh"]
        )
        .0,
        "the watched session"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", "died", "@ae_agent", "lead"]
        )
        .0
    );
    // The SLOT is what resolves `agent_bin.main=claude`; without it the
    // descendant probe is Unknown and Unknown is deliberately not dead.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", "died", "@ae_slot", "main"]
        )
        .0
    );

    let reached = watch_until(&meta_dir, &socket, &scratch, "died", || {
        events(&meta_dir).contains("dropped to shell")
    });
    let log = events(&meta_dir);
    kill_server(&socket, &scratch);
    assert!(reached, "the dead pane must be alerted within the budget");
    assert_eq!(
        log.matches("dropped to shell").count(),
        1,
        "latched: one alert however many cycles ran: {log}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// A shell pane stamped as the main seat, with the daemon on its own thread.
fn stamped_shell(
    meta_dir: &Path,
    socket: &Path,
    scratch: &Path,
    session: &str,
    knobs: Knobs,
) -> std::thread::JoinHandle<()> {
    for words in [
        vec!["new-session", "-d", "-s", session, "sh"],
        vec!["set-option", "-p", "-t", session, "@ae_agent", "lead"],
        vec!["set-option", "-p", "-t", session, "@ae_slot", "main"],
    ] {
        assert!(tmux(socket, scratch, &words).0, "{}", words.join(" "));
    }
    let dir = meta_dir.to_path_buf();
    std::thread::spawn(move || {
        let _ = run(&dir, knobs, &mut Vec::new(), &mut Vec::new());
    })
}

fn journal_shows(meta_dir: &Path, needle: &str) {
    let deadline = Instant::now() + BUDGET;
    while Instant::now() < deadline && !events(meta_dir).contains(needle) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_fresh_shell_is_silent_then_alerted_then_cleared_by_its_agent() {
    let scratch = scratch("grace");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let meta_dir = plant(&scratch.join("home"), "born", &socket, None);
    // A launch began this second: the shell below is a seat still starting.
    ae::store::open(&meta_dir)
        .stamp_launch_attempt(ae::time::Timestamp::now().epoch())
        .expect("the attempt stamp");
    // Five-second cycles: the two-cycle grace outlasts any one cycle's cost.
    let slow = Knobs {
        interval_secs: 5,
        ..quick()
    };
    let daemon = stamped_shell(&meta_dir, &socket, &scratch, "born", slow);
    std::thread::sleep(Duration::from_secs(6));
    let silent = !events(&meta_dir).contains("dropped to shell");
    assert!(silent, "silent while young");
    journal_shows(&meta_dir, "dropped to shell");
    let alerted = events(&meta_dir).contains("dropped to shell");
    assert!(alerted, "alerted once old");
    // The agent's own declaration proves it alive; the daemon retracts.
    let now = ae::time::Timestamp::now();
    let line = ae::state::event_line(now, "lead", "state", "working", "alive");
    ae::store::open(&meta_dir)
        .append_event(&line)
        .expect("the declaration");
    journal_shows(&meta_dir, "dead-cleared");
    let _ = tmux(&socket, &scratch, &["kill-session", "-t", "born"]);
    let _ = daemon.join();
    let log = events(&meta_dir);
    assert!(log.contains("dead-cleared"), "the recovery");
    let at = log.find("\"action\":\"state\"").expect("the declaration");
    let alerts = log[..at].matches("dropped to shell").count();
    assert_eq!(alerts, 1, "latched: {log}");
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn the_branch_pair_is_published_on_the_session_the_daemon_watches() {
    // The pane's per-cycle git read.
    let scratch = scratch("branch");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let work = scratch.join("repo");
    assert!(fs::create_dir_all(&work).is_ok(), "a work dir");
    for words in [
        vec!["init", "-q", "-b", "slice-a3"],
        vec!["config", "user.email", "t@example.invalid"],
        vec!["config", "user.name", "t"],
        vec!["commit", "-q", "--allow-empty", "-m", "root"],
    ] {
        assert!(git(&work, &scratch, &words), "git {words:?} must succeed");
    }
    // An uncommitted TRACKED change, so the display value must carry the marker
    // and the machine value must not.
    assert!(fs::write(work.join("f"), "one").is_ok());
    assert!(git(&work, &scratch, &["add", "f"]));

    let meta_dir = plant(&root, "branchy", &socket, Some(&work));
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "branchy", "exec cat"]
        )
        .0,
        "the watched session"
    );

    let read = |name: &str| {
        tmux(
            &socket,
            &scratch,
            &["show-options", "-v", "-t", "branchy", name],
        )
        .1
        .trim()
        .to_owned()
    };
    // Both readings are taken INSIDE the wait: `watch_until` stops the daemon by
    // killing the session, and a killed session has no options left to show.
    let seen = std::cell::RefCell::new((String::new(), String::new()));
    let reached = watch_until(&meta_dir, &socket, &scratch, "branchy", || {
        let machine = read("@ae_branch_name");
        if machine != "slice-a3" {
            return false;
        }
        *seen.borrow_mut() = (machine, read("@ae_branch_status"));
        true
    });
    let (machine, display) = seen.into_inner();
    kill_server(&socket, &scratch);
    assert!(reached, "the machine branch value must be published");
    assert_eq!(machine, "slice-a3", "untrimmed, undecorated");
    assert_eq!(
        display, "slice-a3*",
        "the DISPLAY value carries the dirty marker; tmux trims the leading space \
         off `show-options -v`"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// A daemon that starts takes the health segment back from a stop.
///
/// The stop before it writes an "off" segment onto the session, so this is the
/// half that makes `watchdog start` need no repair step of its own: the daemon
/// publishes over that value on its own way up, and nothing has to remember to
/// clear it first.
#[test]
fn a_starting_daemon_replaces_the_off_segment_a_stop_left_behind() {
    let scratch = scratch("wdon");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "wdon", &socket, None);
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "wdon", "exec cat"]
        )
        .0,
        "the watched session"
    );

    // Exactly what a stop leaves behind.
    let health = ae::tmux::WATCHDOG_STATUS_OPTION;
    let off = ae::theme::watchdog_off_segment(&ae::theme::Look::DEFAULT);
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-t", "wdon", health, &off]
        )
        .0,
        "the off segment a stop writes"
    );

    // The reading is taken INSIDE the wait: `watch_until` stops the daemon by
    // killing the session, and a killed session has no options left to show.
    let seen = std::cell::RefCell::new(String::new());
    let reached = watch_until(&meta_dir, &socket, &scratch, "wdon", || {
        let now = tmux(
            &socket,
            &scratch,
            &["show-options", "-v", "-t", "wdon", health],
        )
        .1
        .trim()
        .to_owned();
        if now.is_empty() || now == off {
            return false;
        }
        *seen.borrow_mut() = now;
        true
    });
    let published = seen.into_inner();
    kill_server(&socket, &scratch);
    assert!(
        reached,
        "a started daemon must publish over the off segment, on its own"
    );
    assert_ne!(published, off, "and what it published is its own health");
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn the_legacy_reap_refuses_a_pane_that_belongs_to_someone_else() {
    // A pane id is server-local and REUSED, so the reap may not act on an id
    // alone.
    let scratch = scratch("reap");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let server = server_of(&socket);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "ours", &socket, None);

    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", "ours"]).0);
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", "theirs"]).0);
    let foreign = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "theirs", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let ours = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "ours", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let unstamped =
        watchdog_glue::kill_owned_pane(&server, &ours, "ours", Some("_shepherd"), &mut Vec::new());
    // Stamp OUR pane as a live agent — it is the pane a wrong reap would take.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", &ours, "@ae_agent", "lead"]
        )
        .0
    );

    let mut err = Vec::new();
    let foreign_verdict =
        watchdog_glue::kill_owned_pane(&server, &foreign, "ours", Some("_shepherd"), &mut err);
    let stamp_verdict =
        watchdog_glue::kill_owned_pane(&server, &ours, "ours", Some("_shepherd"), &mut err);
    let created = watchdog_glue::kill_created_pane(&server, &ours, "ours", "_shepherd", &mut err);
    // The artifacts a reap cleans up regardless, and the pane it must NOT find.
    assert!(fs::write(meta_dir.join(".loop.pid"), "4242\n").is_ok());
    let mut reap_err = Vec::new();
    let reaped = watchdog_glue::reap_legacy(&server, "ours", &meta_dir, &mut reap_err);

    let both_alive = tmux(&socket, &scratch, &["list-panes", "-a", "-F", "#{pane_id}"]).1;
    let diagnostics = String::from_utf8_lossy(&err).into_owned();
    kill_server(&socket, &scratch);

    assert_eq!(
        foreign_verdict.ok(),
        Some(KillOutcome::WrongSession("theirs".to_owned())),
        "a pane in another session is refused by NAME, not by silence"
    );
    assert_eq!(
        stamp_verdict.ok(),
        Some(KillOutcome::WrongAgent("lead".to_owned())),
        "our own agent's pane is refused because its stamp disagrees"
    );
    assert_eq!(
        (unstamped.ok(), created.ok()),
        (
            Some(KillOutcome::WrongAgent(String::new())),
            Some(KillOutcome::WrongAgent("lead".to_owned()))
        ),
        "an owned kill refuses an unstamped pane; a created-pane kill refuses a foreign stamp"
    );
    assert!(
        both_alive.contains(&foreign) && both_alive.contains(&ours),
        "neither refused pane may be killed: {both_alive}"
    );
    assert!(
        diagnostics.contains("refusing to kill pane") && diagnostics.contains("stale pane id"),
        "a refusal is LOUD: {diagnostics}"
    );
    assert_eq!(
        reaped.ok(),
        Some(LegacyScan::Listed(Vec::new())),
        "no legacy pane exists, so nothing is reported reaped"
    );
    assert!(
        fs::read_to_string(meta_dir.join(".loop.pid")).is_err(),
        "the stale artifact is cleaned up even with no pane to kill"
    );
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn the_legacy_reap_takes_the_pane_it_does_own_and_its_artifacts_with_it() {
    // The POSITIVE half.
    let scratch = scratch("reaped");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let server = server_of(&socket);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "ours", &socket, None);

    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", "ours"]).0);
    let legacy = tmux(
        &socket,
        &scratch,
        &["split-window", "-d", "-t", "ours", "-P", "-F", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-p", "-t", &legacy, "@ae_agent", "_shepherd"]
        )
        .0
    );
    assert!(fs::write(meta_dir.join(".shepherd.pid"), "4242\n").is_ok());
    assert!(fs::write(meta_dir.join(".shepherd.status"), "stale\n").is_ok());

    let mut err = Vec::new();
    let reaped = watchdog_glue::reap_legacy(&server, "ours", &meta_dir, &mut err);
    let panes = tmux(&socket, &scratch, &["list-panes", "-a", "-F", "#{pane_id}"]).1;
    let diagnostics = String::from_utf8_lossy(&err).into_owned();
    kill_server(&socket, &scratch);

    assert_eq!(
        reaped.ok(),
        Some(LegacyScan::Listed(vec![LegacyReap {
            name: "shepherd",
            pane: legacy.clone(),
            outcome: KillOutcome::Killed,
        }])),
        "the reap reports which legacy watchdog it found, on which pane, and that the kill ran"
    );
    assert!(
        !panes.contains(&legacy),
        "the legacy pane is gone: {panes} still holds {legacy}"
    );
    assert!(
        diagnostics.is_empty(),
        "a POSITIVE match is silent; only a refusal is loud: {diagnostics}"
    );
    for artifact in [".shepherd.pid", ".shepherd.status"] {
        assert!(
            fs::read_to_string(meta_dir.join(artifact)).is_err(),
            "{artifact} must be cleaned up"
        );
    }
    let _ = fs::remove_dir_all(&scratch);
}

#[test]
fn the_legacy_reap_keeps_the_artifacts_of_a_pane_it_could_not_kill() {
    // Fail closed per name: a refused kill keeps that watchdog's pidfile and
    // status, while a name with no pane is still cleaned up. The server itself
    // refuses `kill-pane` (a command alias), with the pane alive.
    let scratch = scratch("reapkept");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let server = server_of(&socket);
    let meta_dir = plant(&scratch.join("home"), "ours", &socket, None);
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", "ours"]).0);
    let split = ["split-window", "-d", "-t", "ours", "-P", "-F", "#{pane_id}"];
    let legacy = tmux(&socket, &scratch, &split).1.trim().to_owned();
    let stamp = ["set-option", "-p", "-t", &legacy, "@ae_agent", "_shepherd"];
    assert!(tmux(&socket, &scratch, &stamp).0);
    super::refusal_rig::refuse_kill_pane(&|words: &[&str]| tmux(&socket, &scratch, words));
    for artifact in [
        ".shepherd.pid",
        ".shepherd.status",
        ".loop.pid",
        ".loop.status",
    ] {
        assert!(fs::write(meta_dir.join(artifact), "4242\n").is_ok());
    }

    let reaped = watchdog_glue::reap_legacy(&server, "ours", &meta_dir, &mut Vec::new());
    let panes = tmux(&socket, &scratch, &["list-panes", "-a", "-F", "#{pane_id}"]).1;
    let kept = |artifact: &str| fs::read_to_string(meta_dir.join(artifact)).is_ok();
    let artifacts = [
        ".shepherd.pid",
        ".shepherd.status",
        ".loop.pid",
        ".loop.status",
    ]
    .map(kept);
    kill_server(&socket, &scratch);
    let _ = fs::remove_dir_all(&scratch);

    let failed = KillOutcome::KillFailed("the pane is still listed".to_owned());
    let found = vec![LegacyReap {
        name: "shepherd",
        pane: legacy.clone(),
        outcome: failed,
    }];
    assert_eq!(
        reaped.ok(),
        Some(LegacyScan::Listed(found)),
        "the refused kill is reported, not reaped"
    );
    assert!(
        panes.contains(&legacy),
        "the refused pane is alive: {panes}"
    );
    assert_eq!(
        artifacts,
        [true, true, false, false],
        "refused name kept, paneless name cleaned"
    );
}

#[test]
fn the_daemon_journals_what_its_legacy_reap_could_not_settle() {
    // A launch or a resume starts the daemon with no caller to refuse to, so
    // its journal records the reap: a listing that never answered, and a
    // legacy pane it found but could not take.
    let scratch = scratch("reapjournal");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let meta_dir = plant(&scratch.join("home"), "ours", &socket, None);
    let run_tmux = |words: &[&str]| tmux(&socket, &scratch, words);
    let reaps = || -> Vec<String> {
        events(&meta_dir)
            .lines()
            .filter(|line| line.contains("\"action\":\"legacy-reap\""))
            .map(str::to_owned)
            .collect()
    };
    // Phase 1: the server answers without `ours`, so the listing fails and
    // the daemon, its session proven gone, returns on its own.
    assert!(run_tmux(&["new-session", "-d", "-s", "keeper", "sleep", "60"]).0);
    watch_until(&meta_dir, &socket, &scratch, "ours", || true);
    let unlisted = reaps();
    // Phase 2: a legacy pane the ownership probe reads as someone else's.
    let pane = super::refusal_rig::linked(&run_tmux, "ours", "theirs", "ae-monitor", "_shepherd");
    let journaled = watch_until(&meta_dir, &socket, &scratch, "ours", || reaps().len() > 1);
    let found = reaps();

    let words = "the panes could not be listed, so a legacy watchdog cannot be ruled out";
    assert!(
        unlisted.len() == 1 && unlisted[0].contains(words),
        "one note names the unlisted reap: {unlisted:?}"
    );
    let refused = format!(
        "legacy _shepherd pane {pane} could not be killed (it belongs to session 'theirs', not 'ours')"
    );
    assert!(
        journaled && found.len() == 2 && found[1].contains(&refused),
        "one more note names the refused pane: {found:?}"
    );
    assert!(
        found
            .iter()
            .all(|line| line.contains("\"actor\":\"watchdog\"") && !line.contains("\"target\":")),
        "each note is the watchdog's and names no seat: {found:?}"
    );
}

#[test]
fn the_legacy_reap_keeps_its_artifacts_when_the_panes_cannot_be_listed() {
    // #197.2: a listing that never answered is not "no legacy pane". The reap
    // keeps `<name>.pid`/`.status` (fail closed, as a refused kill keeps its
    // pidfile) and names the gap, or a silent server would leave legacy panes
    // running without a note.
    let scratch = scratch("reapunlisted");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let server = server_of(&socket);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "ours", &socket, None);
    // NO server is started: the enumeration cannot answer.
    assert!(fs::write(meta_dir.join(".loop.pid"), "4242\n").is_ok());
    assert!(fs::write(meta_dir.join(".loop.status"), "stale\n").is_ok());

    let mut err = Vec::new();
    let reaped = watchdog_glue::reap_legacy(&server, "ours", &meta_dir, &mut err);
    let diagnostics = String::from_utf8_lossy(&err).into_owned();
    let pid_survives = fs::read_to_string(meta_dir.join(".loop.pid")).is_ok();
    let status_survives = fs::read_to_string(meta_dir.join(".loop.status")).is_ok();
    kill_server(&socket, &scratch);
    let _ = fs::remove_dir_all(&scratch);

    assert_eq!(
        reaped.ok(),
        Some(LegacyScan::Unlisted),
        "nothing may be reported reaped on a listing that never answered"
    );
    assert!(
        diagnostics.contains("could not list the panes"),
        "the listing gap is named: {diagnostics}"
    );
    assert!(
        pid_survives,
        "the legacy pidfile is kept when the panes cannot be listed"
    );
    assert!(
        status_survives,
        "the legacy status is kept when the panes cannot be listed"
    );
}

#[test]
fn an_unreadable_pane_is_refused_rather_than_taken_on_faith() {
    // The FAIL-CLOSED half, and the one a mock cannot exhibit: measured on a
    // real server, an unknown pane answers rc 0 with an empty session and an
    // unknown server answers rc 1. Every refusal names itself (#194): silence
    // let callers report success over a kill that never ran.
    let scratch = scratch("unread");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let server = server_of(&socket);
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", "solo"]).0);

    let mut err = Vec::new();
    let missing = watchdog_glue::kill_owned_pane(&server, "%999", "solo", Some("_loop"), &mut err);
    kill_server(&socket, &scratch);
    // The server is gone now, so this second probe cannot answer at all.
    let unreachable =
        watchdog_glue::kill_owned_pane(&server, "%0", "solo", Some("_loop"), &mut err);

    assert_eq!(missing.ok(), Some(KillOutcome::Unreadable));
    assert_eq!(unreachable.ok(), Some(KillOutcome::Unreadable));
    let diagnostics = String::from_utf8_lossy(&err).into_owned();
    for pane in ["%999", "%0"] {
        assert!(
            diagnostics.contains(&format!("refusing to kill pane {pane}")),
            "an unreadable pane names itself ({pane}): {diagnostics}"
        );
    }
    let _ = fs::remove_dir_all(&scratch);
}

/// A writer that fails the way a closed pipe does.
struct Broken;

impl std::io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_daemon_that_dies_between_publish_and_watch_takes_its_pidfile_with_it() {
    // Colead gate 135cf36a: `run` published the pidfile, then hit `?` on the
    // banner write (stdout a closed pipe) and left `.watchdog.pid` naming an
    // exited process — `watchdog status` then reported a daemon that was not
    // there. The release is RAII now, and this arm is the failing write that
    // proves every exit after publish releases.
    let scratch = scratch("pidfile-raii");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "raii", &socket, None);
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "raii", "exec cat"]
        )
        .0,
        "the watched session"
    );

    let mut err = Vec::new();
    let outcome = run(&meta_dir, quick(), &mut Broken, &mut err);
    let pidfile = meta_dir.join(".watchdog.pid");
    let leaked = pidfile.exists();
    kill_server(&socket, &scratch);

    assert!(
        outcome.is_err(),
        "the broken stdout must surface as the run's error"
    );
    assert!(
        !leaked,
        "the pidfile must not outlive the daemon that published it: {}",
        pidfile.display()
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// A session whose codex seat is still `pending`, with its own `HOME` holding
/// the conversation log a recovery has to find.
fn plant_pending_codex(root: &Path, session: &str, socket: &Path, work_dir: &Path) -> PathBuf {
    let meta_dir = root.join("sessions").join(session);
    assert!(fs::create_dir_all(&meta_dir).is_ok(), "a session meta dir");
    let meta = format!(
        "mode=local\nsession={session}\ntmux_server_kind=socket\ntmux_server={socket}\n\
         work_dir={work_dir}\nschema=2\nseat.main=lead\nprofile.main=cx\n\
         agent_bin.main=codex\nharness_session.main=pending\ncapture_floor.main=1\n\
         launch_id.main=tok-recover\n",
        socket = socket.display(),
        work_dir = work_dir.display(),
    );
    assert!(fs::write(meta_dir.join("meta"), meta).is_ok(), "the record");
    meta_dir
}

#[test]
fn a_pending_codex_seat_is_recovered_by_the_running_watchdog() {
    // The recovery is a look the daemon takes itself, in-process.
    let scratch = scratch("recover");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let home = scratch.join("toolhome");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok(), "the work dir");
    let meta_dir = plant_pending_codex(&root, "pending", &socket, &project);

    // Codex partitions its logs by local date; the UTC day is always among the
    // days the scan reads, and this rollout is born now.
    let day = ae::time::Timestamp::now().to_string()[..10].replace('-', "/");
    let logs = home.join(".codex").join("sessions").join(&day);
    let started = ae::time::Timestamp::now();
    assert!(fs::create_dir_all(&logs).is_ok(), "a codex day directory");
    assert!(
        fs::write(
            logs.join("rollout-mine.jsonl"),
            format!(
                "{{\"timestamp\":\"{started}\",\"id\":\"0191aaaa-bbbb-cccc\",\"cwd\":\"{}\"}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID=tok-recover\"}}]}}}}\n",
                project.display()
            ),
        )
        .is_ok(),
        "this seat's conversation"
    );
    // Another launch's log, in another directory and carrying no token: picking
    // it would mean neither filter ran.
    assert!(
        fs::write(
            logs.join("rollout-other.jsonl"),
            "{\"id\":\"0191dddd-eeee-ffff\",\"cwd\":\"/nowhere\"}\n",
        )
        .is_ok(),
        "a stranger's conversation"
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "pending", "exec cat"]
        )
        .0,
        "the watched session"
    );

    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let spawned = super::cli::ae()
        .arg("_watchdog-run")
        .arg(&meta_dir)
        .args(["--interval", "1", "--tg-supervise-secs", "0"])
        .env("HOME", &home)
        .stdout(fs::File::create(&daemon_out).expect("a stdout sink"))
        .stderr(fs::File::create(&daemon_err).expect("a stderr sink"))
        .spawn();
    let mut child = spawned.expect("the ae binary should spawn");

    let recovered = |meta: &str| meta.contains("harness_session.main=0191aaaa-bbbb-cccc");
    let deadline = Instant::now() + BUDGET;
    let mut landed = false;
    while Instant::now() < deadline {
        if recovered(&fs::read_to_string(meta_dir.join("meta")).unwrap_or_default()) {
            landed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    // Stop the daemon the way its own docs say it stops, then make sure the
    // process is gone whatever it decided — a leaked watchdog outlives the
    // suite and watches a session the next arm is about to reuse.
    let _ = tmux(&socket, &scratch, &["kill-session", "-t", "pending"]);
    let stop = Instant::now() + BUDGET;
    while Instant::now() < stop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    let log = events(&meta_dir);
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    kill_server(&socket, &scratch);

    assert!(
        landed,
        "the pending seat must be recovered within the budget:\n{meta}\n{diagnostics}"
    );
    assert!(
        !meta.contains("0191dddd-eeee-ffff"),
        "another launch's conversation was captured:\n{meta}"
    );
    assert_eq!(
        meta.matches("harness_session.main=").count(),
        1,
        "the row was replaced, not appended:\n{meta}"
    );
    // The recovery is otherwise SILENT — the id lands in meta and nothing else
    // would ever say it had — so the event is the durable record of it.
    assert!(
        log.contains("\"action\":\"recover\"") && log.contains("captured codex session id"),
        "the recovery must be journalled:\n{log}"
    );
    assert!(
        log.contains("0191aaaa-bbbb-cccc"),
        "the event refers to the captured id:\n{log}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// The Telegram bridge revive, run BY THE DAEMON ITSELF.
#[test]
fn a_watchdog_tick_revives_the_telegram_bridge_in_process() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = scratch("tgrevive");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let work_dir = scratch.join("project");
    assert!(fs::create_dir_all(&work_dir).is_ok(), "the work dir");
    let meta_dir = plant(&root, "tgrev", &socket, Some(&work_dir));

    // The intent the revive reads, and the credentials it validates before it
    // spawns anything.
    let token = root.join("token");
    assert!(
        fs::write(&token, "111:fake-token-never-used\n").is_ok(),
        "a token"
    );
    assert!(
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).is_ok(),
        "a privately readable token"
    );
    let config = root.join("config");
    assert!(
        fs::write(
            &config,
            format!(
                "[telegram]\nenabled = true\ntoken_file = {}\nchat_id = 42\n",
                token.display()
            ),
        )
        .is_ok(),
        "the intent"
    );
    // The tick reads the config meta RECORDS, which is what a launch wrote.
    let meta = fs::read_to_string(meta_dir.join("meta")).unwrap_or_default();
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!("{meta}config={}\n", config.display()),
        )
        .is_ok(),
        "the recorded config"
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "tgrev", "exec cat"]
        )
        .0,
        "the watched session"
    );

    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let spawned = super::cli::ae()
        .arg("_watchdog-run")
        .arg(&meta_dir)
        .args(["--interval", "1", "--tg-supervise-secs", "1"])
        .env("HOME", &scratch)
        .stdout(fs::File::create(&daemon_out).expect("a stdout sink"))
        .stderr(fs::File::create(&daemon_err).expect("a stderr sink"))
        .spawn();
    let mut child = spawned.expect("the ae binary should spawn");

    let deadline = Instant::now() + BUDGET;
    let mut revived = false;
    while Instant::now() < deadline {
        let (_, listed) = tmux(
            &socket,
            &scratch,
            &["list-sessions", "-F", "#{session_name}"],
        );
        if listed.lines().any(|name| name == "ae-telegram") {
            revived = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let _ = tmux(&socket, &scratch, &["kill-session", "-t", "tgrev"]);
    let stop = Instant::now() + BUDGET;
    while Instant::now() < stop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    let refusal =
        fs::read_to_string(root.join("telegram").join("autostart-refusal")).unwrap_or_default();
    kill_server(&socket, &scratch);

    assert!(
        revived,
        "the tick must start the bridge on the session's own server\n\
         daemon stderr: {diagnostics}\nrefusal record: {refusal}"
    );
    assert!(
        refusal.is_empty(),
        "a started bridge records no refusal: {refusal}"
    );
}

/// The daemon publishes each window's named agents and retires the old
/// session-wide roster.
#[test]
fn the_window_agents_are_published_by_a_running_daemon() {
    let scratch = scratch("roster");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "rostered", &socket, None);

    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "rostered", "exec cat"]
        )
        .0,
        "the watched session"
    );
    for (option, value) in [("@ae_agent", "lead"), ("@ae_slot", "main")] {
        assert!(
            tmux(
                &socket,
                &scratch,
                &["set-option", "-p", "-t", "rostered", option, value]
            )
            .0
        );
    }
    // The window table a launch bakes, so the glyph has somewhere to render.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "rostered",
                "window-status-format",
                "#I:#{?#{@ae_window_agents},#{@ae_window_agents},#W}#F",
            ],
        )
        .0
    );

    let read = |args: &[&str]| tmux(&socket, &scratch, args).1.trim().to_owned();
    let seen = std::cell::RefCell::new(String::new());
    let reached = watch_until(&meta_dir, &socket, &scratch, "rostered", || {
        let window = read(&[
            "show-options",
            "-wv",
            "-t",
            "rostered:0",
            "@ae_window_agents",
        ]);
        if window.is_empty() {
            return false;
        }
        *seen.borrow_mut() = window;
        true
    });
    let window = seen.into_inner();
    assert!(
        reached,
        "the daemon published window agents within the budget"
    );

    // `<glyph><name>`: the live mark first, then the bare name, and no alias.
    assert!(
        window.starts_with("#[fg=") && window.contains("#[default]lead"),
        "the window entry leads with a styled mark then the bare name: {window:?}"
    );
    assert!(
        !window.contains(':'),
        "no alias prefix leaks in: {window:?}"
    );
    let retired = concat!("@ae_agents_", "status");
    assert!(
        read(&["show-options", "-v", "-t", "rostered", retired]).is_empty(),
        "the retired session roster stays unset"
    );
}

/// A cached Working verdict animates at ticker cadence even while its pane is
/// producing no terminal output.
#[test]
fn a_working_verdict_pulse_changes_between_ticks() {
    let scratch = scratch("spinner");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let meta_dir = plant(&root, "spinning", &socket, None);
    let meta = fs::read_to_string(meta_dir.join("meta")).expect("the planted record");
    assert!(
        fs::write(
            meta_dir.join("meta"),
            meta.replace("agent_bin.main=claude", "agent_bin.main=sleep")
        )
        .is_ok(),
        "the quiet pane's binary"
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "spinning", "exec sleep 120"]
        )
        .0,
        "the quiet watched session"
    );
    stamp_agent(&socket, &scratch, "spinning");
    let attach = format!(
        "exec env -u TMUX tmux -S {} attach-session -t spinning",
        socket.display()
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "viewer", &attach]
        )
        .0,
        "a real client watches the target session"
    );
    let deadline = Instant::now() + BUDGET;
    while Instant::now() < deadline
        && tmux(
            &socket,
            &scratch,
            &[
                "display-message",
                "-p",
                "-t",
                "spinning",
                "#{session_attached}",
            ],
        )
        .1
        .trim()
            == "0"
    {
        std::thread::sleep(Duration::from_millis(50));
    }

    let read = || {
        tmux(
            &socket,
            &scratch,
            &["show-options", "-pv", "-t", "spinning", "@ae_pane_state"],
        )
        .1
        .trim()
        .to_owned()
    };
    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let mut child = spawn_watchdog(&meta_dir, &root, &daemon_out, &daemon_err, "60")
        .expect("the watchdog binary should spawn");

    let deadline = Instant::now() + BUDGET;
    let first = loop {
        let state = read();
        if state.ends_with(" working") {
            break Some(state);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut states = first.into_iter().collect::<Vec<_>>();
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(200));
        states.push(read());
    }
    let advanced = states
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        >= 2;

    stop_watchdog(&mut child, &socket, &scratch, "spinning");
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    assert!(
        advanced,
        "pulse stayed frozen across watchdog ticks: {states:?}\n\
         daemon stderr: {diagnostics}"
    );
}

/// The session an OLDER CORE left behind: identities on its panes, and the
/// drawn-name option nowhere.
fn plant_unlabelled(
    root: &Path,
    session: &str,
    socket: &Path,
    work_dir: &Path,
    scratch: &Path,
) -> PathBuf {
    let meta_dir = root.join("sessions").join(session);
    assert!(fs::create_dir_all(&meta_dir).is_ok(), "a session meta dir");
    assert!(
        fs::write(
            meta_dir.join("meta"),
            format!(
                "mode=local\nsession={session}\ntmux_server_kind=socket\ntmux_server={socket}\n\
                 work_dir={work_dir}\nschema=2\nseat.main=lead\nprofile.main=sh\n\
                 agent_bin.main=cat\n",
                socket = socket.display(),
                work_dir = work_dir.display(),
            ),
        )
        .is_ok(),
        "the record"
    );
    assert!(
        tmux(
            socket,
            scratch,
            &["new-session", "-d", "-s", session, "exec cat"]
        )
        .0,
        "the watched session"
    );
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "new-window",
                "-d",
                "-t",
                &format!("{session}:99"),
                "-n",
                "ae-monitor",
                "exec cat"
            ]
        )
        .0,
        "its monitor window"
    );
    for (target, agent) in [
        (format!("{session}:0.0"), "lead"),
        (format!("{session}:99.0"), "_events"),
    ] {
        assert!(
            tmux(
                socket,
                scratch,
                &["set-option", "-p", "-t", &target, "@ae_agent", agent]
            )
            .0,
            "an identity on {target}"
        );
    }
    meta_dir
}

/// A session UPGRADED IN PLACE gets its drawn agent names back.
///
/// The pane border reads `@ae_agent_label`, which a session launched by an
/// older core does not have — only the identity beside it. So the running
/// daemon backfills the label every cycle, for the monitor's own panes as well
/// as for the agents, and this drives a real one to prove it.
#[test]
fn the_running_watchdog_backfills_the_drawn_agent_names() {
    let scratch = scratch("label");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("home");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok(), "the work dir");
    let session = "relabel";
    let meta_dir = plant_unlabelled(&root, session, &socket, &project, &scratch);

    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let mut child = super::cli::ae()
        .arg("_watchdog-run")
        .arg(&meta_dir)
        .args(["--interval", "1", "--tg-supervise-secs", "0"])
        .env("HOME", &root)
        .stdout(fs::File::create(&daemon_out).expect("a stdout sink"))
        .stderr(fs::File::create(&daemon_err).expect("a stderr sink"))
        .spawn()
        .expect("the ae binary should spawn");

    let label = |target: &str| {
        tmux(
            &socket,
            &scratch,
            &[
                "show-options",
                "-pv",
                "-t",
                target,
                ae::theme::AGENT_LABEL_OPTION,
            ],
        )
        .1
        .trim()
        .to_owned()
    };
    let agent_pane = format!("{session}:0.0");
    let monitor_pane = format!("{session}:99.0");
    let deadline = Instant::now() + BUDGET;
    let mut landed = (String::new(), String::new());
    while Instant::now() < deadline {
        landed = (label(&agent_pane), label(&monitor_pane));
        if !landed.0.is_empty() && !landed.1.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let _ = tmux(&socket, &scratch, &["kill-session", "-t", session]);
    let stop = Instant::now() + BUDGET;
    while Instant::now() < stop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    kill_server(&socket, &scratch);

    let (agent, monitor) = landed;
    assert_eq!(
        agent, "lead",
        "the agent pane's drawn name is backfilled: {diagnostics}"
    );
    // BEFORE the filter that drops the monitor's panes from the marks: they are
    // filtered out of the rollup and still draw a border title. And the leading
    // underscore is the lookup's marker, not part of the name.
    assert_eq!(
        monitor, "events",
        "the monitor pane too, without its marker: {diagnostics}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// THE POINT of adoption, against a real server: a session whose watchdog is
/// not running gets its fleet strip from a peer's — and gets NOTHING else.
///
/// Two ae sessions on one private socket. Only `adoptera` runs a daemon, so
/// `adoptedb` is exactly the session the human reported: alive, listed by `ae
/// list`, and with an empty second status line nobody was filling. The arm
/// proves all three halves of the rule — the strip arrives, it lists both
/// sessions, and the WHOLE of the rest of B's option table is untouched — and
/// then that the owner coming back takes the line straight back.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real two-session fixture: the arm IS the sequence, and splitting it \
              would hide which assertion the daemon's timing belongs to"
)]
fn a_running_watchdog_fills_a_watchdogless_peers_fleet_strip_and_writes_nothing_else() {
    let scratch = scratch("adopt");
    require_tmux(&scratch);
    let socket = scratch.join("s");
    let _cleanup = Cleanup::new(&socket, &scratch);
    let root = scratch.join("state");
    let tool_home = scratch.join("tool-home");
    let config = root.join("config");
    assert!(fs::create_dir_all(&root).is_ok(), "a state root");
    assert!(fs::create_dir_all(&tool_home).is_ok(), "a tool home");
    assert!(
        fs::write(&config, "[profiles]\ncl = claude\n").is_ok(),
        "a config the daemon can read"
    );
    let adopter = plant(&root, "adoptera", &socket, None);
    let peer = plant(&root, "adoptedb", &socket, None);

    // Both sessions carry the ownership pair a launch stamps: the marker that
    // says "an ae session" and the home that says WHICH ae owns it. Without
    // both, the adopter must refuse to write — which is the rest of this arm.
    for session in ["adoptera", "adoptedb"] {
        assert!(
            tmux(&socket, &scratch, &["new-session", "-d", "-s", session]).0,
            "a real session for {session}"
        );
        for (name, value) in [
            (ae::tmux::OWNERSHIP_VARIABLE, "1"),
            (ae::tmux::HOME_VARIABLE, &root.display().to_string()),
        ] {
            assert!(
                tmux(
                    &socket,
                    &scratch,
                    &["set-environment", "-t", session, name, value],
                )
                .0,
                "{session} declares {name}"
            );
        }
    }

    let option = |session: &str, name: &str| {
        tmux(
            &socket,
            &scratch,
            &[
                "display-message",
                "-p",
                "-t",
                session,
                &format!("#{{{name}}}"),
            ],
        )
        .1
        .trim()
        .to_owned()
    };
    // Every option B carries, as one block: the diff at the end is taken over
    // this, so a second option arriving on B fails the arm whatever it is.
    let table = |session: &str| {
        let mut rows: Vec<String> = tmux(&socket, &scratch, &["show-options", "-t", session])
            .1
            .lines()
            .filter(|line| !line.starts_with(ae::theme::FLEET_STRIP_OPTION))
            .map(ToOwned::to_owned)
            .collect();
        rows.sort();
        rows
    };

    // The stopped proof FIRST, before the snapshot: B has no watchdog, so
    // whatever lands on it from here is the adopter's doing.
    assert_eq!(
        ae::watchdog_glue::read_pid(&peer),
        None,
        "the peer must start with no watchdog of its own"
    );
    assert!(
        option("adoptedb", ae::theme::FLEET_STRIP_OPTION).is_empty(),
        "and with the empty second line the human reported"
    );
    let before = table("adoptedb");

    let daemon_out = scratch.join("daemon-out");
    let daemon_err = scratch.join("daemon-err");
    let mut child = super::cli::ae()
        .arg("_watchdog-run")
        .arg(&adopter)
        .args([
            "--interval",
            "1",
            "--quiet-beat-ms",
            "10",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &tool_home)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .stdout(fs::File::create(&daemon_out).expect("a stdout sink"))
        .stderr(fs::File::create(&daemon_err).expect("a stderr sink"))
        .spawn()
        .expect("the ae binary should spawn");

    let deadline = Instant::now() + BUDGET;
    let mut filled = String::new();
    while Instant::now() < deadline {
        filled = option("adoptedb", ae::theme::FLEET_STRIP_OPTION);
        if filled.contains("adoptera") && filled.contains("adoptedb") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let diagnostics = fs::read_to_string(&daemon_err).unwrap_or_default();
    assert!(
        filled.contains("adoptera") && filled.contains("adoptedb"),
        "the peer's own line must list the whole fleet: {filled:?}\nstderr: {diagnostics}"
    );
    assert!(
        filled.contains("range=session|"),
        "and every row must still be a click target: {filled:?}"
    );
    // B publishes no rank — nothing has ever measured it — so it is on its own
    // strip only because ae's records vouch for it. That is the rankless half.
    assert!(
        option("adoptedb", ae::theme::ATTENTION_RANK_OPTION).is_empty(),
        "the adopter publishes no rank into a session it is not measuring"
    );
    assert_eq!(
        table("adoptedb"),
        before,
        "the fleet strip is the ONLY thing an adopter may write into a peer"
    );

    // The owner comes back. A pidfile naming a process that really is running
    // is the one thing that pauses adoption, so B's line freezes where it is
    // while the adopter's own keeps moving.
    assert!(
        fs::write(
            peer.join(".watchdog.pid"),
            format!("{}\n", std::process::id())
        )
        .is_ok(),
        "a live watchdog registration for the peer"
    );
    assert!(
        tmux(&socket, &scratch, &["new-session", "-d", "-s", "adoptedc"]).0,
        "a third session for the fleet to grow by"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "adoptedc",
                ae::theme::ATTENTION_RANK_OPTION,
                "0",
            ],
        )
        .0,
        "which publishes a rank, so every strip should gain it"
    );
    let frozen = option("adoptedb", ae::theme::FLEET_STRIP_OPTION);
    let deadline = Instant::now() + BUDGET;
    let mut own = String::new();
    while Instant::now() < deadline {
        own = option("adoptera", ae::theme::FLEET_STRIP_OPTION);
        if own.contains("adoptedc") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        own.contains("adoptedc"),
        "the adopter's OWN strip still follows the fleet: {own:?}"
    );
    assert_eq!(
        option("adoptedb", ae::theme::FLEET_STRIP_OPTION),
        frozen,
        "but the peer's is its own daemon's again the moment one is running"
    );

    for session in ["adoptera", "adoptedb", "adoptedc"] {
        let _ = tmux(&socket, &scratch, &["kill-session", "-t", session]);
    }
    let stop = Instant::now() + BUDGET;
    while Instant::now() < stop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    kill_server(&socket, &scratch);
}
