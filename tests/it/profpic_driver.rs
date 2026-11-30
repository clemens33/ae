//! Driver tests of `ae profiles picture` beyond the frozen acceptance (profpic-spec review
//! review-20261130T144427Z-6ac37772): the shared config door refuses a writerless FIFO at the
//! selected global config with exit 1 within a bound, instead of waiting for a writer.
//! Oracle: spec.md "Selected global file is unreadable ... 1", and a picture always returns.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the driver test owns its private fixture and polls its own child to a deadline"
)]

use std::process::Stdio;
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, ae, mkfifo};

/// Far above a loaded lane's start of the binary, far below a hang.
const BOUND: Duration = Duration::from_secs(30);

#[test]
fn a_writerless_fifo_as_the_global_config_is_refused_without_waiting() {
    let scratch = OwnedScratch::root("ppd", "fifo");
    let root = scratch.path();
    mkfifo(&root.join("config"));
    let mut command = ae();
    command
        .env("HOME", root)
        .env("AE_HOME", root.join("state"))
        .env("CONFIG_FILE", root.join("config"))
        .current_dir(root)
        .args(["profiles", "picture"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // The owned child is killed and reaped when it drops, also when an assertion below fails.
    let mut child = command.spawn().expect("start the ae binary");
    let deadline = Instant::now() + BOUND;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        matches!(child.try_wait(), Ok(Some(_))),
        "the picture waited {BOUND:?} for a FIFO writer"
    );
    let output = child
        .wait_with_output()
        .expect("collect the picture output");
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(err.starts_with("ae profiles picture: "), "{err}");
    assert!(output.stdout.is_empty(), "{output:?}");
}
