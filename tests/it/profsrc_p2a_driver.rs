//! Driver case of the evidence store (#257 P2a) that needs a node safe std cannot make: the lock as
//! a FIFO without a writer, through the built binary.

#![allow(
    clippy::disallowed_methods,
    reason = "a test fixture: the loopback listener that no request may reach, and the nodes it left"
)]

use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _};
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, ae, mkfifo};

#[test]
fn a_fifo_at_the_evidence_lock_is_refused_at_once_and_asks_nothing() {
    let scratch = OwnedScratch::root("p2a-driver", "fifo-lock");
    let state = scratch.path().join("state");
    let config = scratch.path().join("global.ini");
    std::fs::write(&config, "[workspace]\nprofile_sources = models.dev\n").expect("config");
    std::fs::create_dir(&state).expect("state root");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(state.join("evidence"))
        .expect("private evidence");
    let lock = state.join("evidence/.evidence.lock");
    mkfifo(&lock);
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!(
        "http://{}/models.json",
        listener.local_addr().expect("address")
    );

    let mut command = ae();
    let mut child = command
        .env("HOME", scratch.path())
        .env("AE_HOME", &state)
        .env("CONFIG_FILE", &config)
        .env("AE_TEST_EVIDENCE_URL", url)
        .current_dir(scratch.path())
        .args(["profiles", "refresh"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the checkout binary");
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().expect("child status").is_none() {
        assert!(Instant::now() < deadline, "the refresh waits on the FIFO");
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().expect("output");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "models.dev: refused: the evidence lock could not be taken\n"
    );
    let node = std::fs::symlink_metadata(&lock).expect("the lock node");
    assert!(node.file_type().is_fifo(), "the node is unchanged");
    assert!(!state.join("evidence/models.dev.json").exists());
    let asked = listener.accept().map_err(|why| why.kind());
    assert!(
        matches!(asked, Err(std::io::ErrorKind::WouldBlock)),
        "{asked:?}"
    );
}
