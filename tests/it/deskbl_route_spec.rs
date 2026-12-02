//! `desk backlog set` and `desk backlog show` through the real helper.
//!
//! Compiles on the base. A parser helper cannot satisfy it.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the route fixture owns its helper link and reads the record it wrote"
)]

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use super::cli::{bounded, helper};
use super::o2guard_p2_spec::{Seat, World};

#[path = "deskbl_base_parser.rs"]
mod base_parser;

fn oracle(bytes: &[u8]) {
    let parsed = base_parser::parse(bytes).expect("base oracle accepts the published desk-record");
    assert_eq!(base_parser::encode(&parsed), bytes);
}

const WAIT: Duration = Duration::from_secs(12);
const MAIN: &[u8] = b"DECIDE\nD1 | urgent\n";
const PARK: &[u8] = b"BACKLOG\nB4 | (was D17) parked-origin\n";

fn link_desk(dir: &Path, bin: &str) {
    let path = dir.join("desk");
    let _ = fs::remove_file(&path);
    std::os::unix::fs::symlink(bin, &path).expect("desk helper link");
}

fn dispatcher(world: &World) -> Seat {
    let overlay = world.root.join("orchestrator.config");
    fs::write(
        &overlay,
        include_str!("../../contrib/aeorchestrator/orchestrator.config"),
    )
    .expect("dispatcher overlay");
    let seat = world.session(
        "deskbl-seat",
        "boss",
        &format!("meta_agent=true\nlocal_config={}\n", overlay.display()),
    );
    let path = seat.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("recorded seat");
    fs::write(&path, format!("{meta}main_pane={}\n", seat.pane)).expect("own main pane");
    link_desk(&seat.dir, env!("CARGO_BIN_EXE_ae"));
    seat
}

fn run(
    world: &World,
    seat: &Seat,
    pane: Option<&str>,
    args: &[&str],
    input: Option<&[u8]>,
) -> Output {
    let mut command = helper(&seat.dir.join("desk"));
    command
        .env("HOME", &world.root)
        .env("AE_HOME", &world.root)
        .env("CONFIG_FILE", world.root.join("config"))
        .env("TMUX_TMPDIR", &world.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &world.sock)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .current_dir(&world.root)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(pane) = pane {
        command
            .env("TMUX", format!("{},0,0", world.sock.display()))
            .env("TMUX_PANE", pane);
    }
    let mut child = command.spawn().expect("desk helper");
    if let Some(bytes) = input {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(bytes)
            .expect("write stdin");
    }
    bounded(child, WAIT).expect("desk helper returned")
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "status {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).expect("stdout")
}

#[test]
#[ignore = "requires AE_DESKBL_BASE built at 08a33b2d7"]
fn the_base_binary_shows_bytes_the_writer_produced() {
    let base =
        std::env::var("AE_DESKBL_BASE").expect("AE_DESKBL_BASE must be an ae built at 08a33b2d7");
    let world = World::new("deskbl-base-show");
    let seat = dispatcher(&world);
    fs::write(world.root.join("board.txt"), MAIN).expect("input");
    ok(&run(
        &world,
        &seat,
        Some(&seat.pane),
        &["set", "board.txt"],
        None,
    ));
    let written = fs::read(seat.dir.join("desk-record")).expect("writer bytes");
    oracle(&written);
    link_desk(&seat.dir, &base);
    let shown = ok(&run(&world, &seat, None, &["show"], None));
    assert!(shown.contains("D1"), "{shown}");
    assert!(shown.contains("urgent"), "{shown}");
    assert!(!shown.contains("BACKLOG"), "{shown}");
}

#[test]
fn desk_backlog_set_persists_and_show_prints_the_origin_without_touching_the_main_record() {
    let world = World::new("deskbl-route");
    let seat = dispatcher(&world);
    fs::write(world.root.join("board.txt"), MAIN).expect("main input");
    ok(&run(
        &world,
        &seat,
        Some(&seat.pane),
        &["set", "board.txt"],
        None,
    ));
    let main_before = fs::read(seat.dir.join("desk-record")).expect("main record");
    let set = run(
        &world,
        &seat,
        Some(&seat.pane),
        &["backlog", "set", "-"],
        Some(PARK),
    );
    assert!(
        set.status.success(),
        "desk backlog set: {}",
        String::from_utf8_lossy(&set.stderr)
    );
    let sidecar = fs::read(seat.dir.join("desk-backlog")).expect("persisted sidecar");
    let sidecar = String::from_utf8(sidecar).expect("sidecar utf-8");
    assert!(sidecar.contains("parked-origin"), "{sidecar}");
    assert!(sidecar.starts_with("ae-desk-backlog 1\n"), "{sidecar}");
    let main_after = fs::read(seat.dir.join("desk-record")).expect("main still there");
    assert_eq!(main_after, main_before);
    oracle(&main_after);
    let backlog_shown = ok(&run(&world, &seat, None, &["backlog", "show"], None));
    assert!(backlog_shown.contains("B4"), "{backlog_shown}");
    assert!(
        backlog_shown.contains("(was D17) parked-origin"),
        "{backlog_shown}"
    );
    let main_shown = ok(&run(&world, &seat, None, &["show"], None));
    assert!(main_shown.contains("urgent"), "{main_shown}");
    assert!(!main_shown.contains("parked-origin"), "{main_shown}");
    assert!(!main_shown.contains("BACKLOG"), "{main_shown}");
}
