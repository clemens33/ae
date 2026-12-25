//! Restart lock acceptance: no thread of a running ae process waits for that
//! process's own error stream.
//!
//! `/orchestrator restart` hung for 68 minutes because `main` held the stderr
//! lock for the life of the bridge while the restart, on the bridge's other
//! thread, printed the trim notice through `std::io::stderr()`.
//!
//! The lock lives in `src/main.rs`, so the child runs that `main`, compiled
//! into this test binary, over the real library. The bridge itself cannot be
//! driven here: its only destination is `https://api.telegram.org`, and the
//! loopback seam exists in the library's unit tests alone. `_quota-feed` stands
//! in for the bridge as the long-running command: it reads its input to the
//! end and touches no state. The child's second thread stands in for the
//! restart.
//!
//! Not covered here: the resume trim that prints the notice, and the restart
//! through the bridge (the seat, the result row, the claim, the answers).

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private scratch directory and child process"
)]

use super::cli::{OwnedScratch, bounded, helper};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CHILD: &str = "real_main::restartlock_main::the_real_main_runs_beside_a_thread_that_prints";
const NOTICE: &str = "a notice from the worker";
/// The whole check, every wait included.
const LIMIT: Duration = Duration::from_secs(30);
/// More than a pipe holds: writing all of it proves that `main` is reading.
const INPUT: usize = 1024 * 1024;

#[test]
fn a_second_thread_can_print_while_the_real_main_runs() {
    let scratch = OwnedScratch::root("restartlock", "main");
    let binary = std::env::current_exe().expect("the integration test binary");
    let until = Instant::now() + LIMIT;
    let left = || until.saturating_duration_since(Instant::now());
    // Dropping the child kills it, so a failed wait leaves no process behind.
    let mut child = helper(&binary)
        .args(["_quota-feed", "--exact", CHILD, "--ignored", "--nocapture"])
        .current_dir(&scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the child starts");

    let stderr = child.stderr.take().expect("the child's error stream");
    let (line, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for read in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = line.send(read);
        }
    });

    let mut stdin = child.stdin.take().expect("the child's input");
    let (fed, reading) = mpsc::channel();
    std::thread::spawn(move || {
        if stdin.write_all(&vec![b' '; INPUT]).is_ok() {
            let _ = fed.send(stdin);
        }
    });
    // Held open from here on, so `main` cannot return before the notice.
    let input = reading
        .recv_timeout(left())
        .expect("GUARD the real main reads its input");

    std::fs::write(scratch.join("go"), "").expect("the worker's signal");
    while !scratch.join("printing").exists() {
        assert!(!left().is_zero(), "GUARD the worker is about to print");
        std::thread::sleep(Duration::from_millis(10));
    }

    let printed = std::iter::from_fn(|| lines.recv_timeout(left()).ok()).any(|said| said == NOTICE);
    assert!(
        printed,
        "a second thread still waits for the error stream that the running main holds"
    );

    drop(input);
    let ended = bounded(child, left()).expect("the child ends with its input");
    let said = String::from_utf8_lossy(&ended.stdout);
    assert!(
        ended.status.success() && said.contains("1 passed"),
        "{:?}: {said}",
        ended.status
    );
}
