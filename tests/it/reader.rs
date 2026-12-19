//! The pane reader against a REAL tmux server.
//!
//! A unit argv pin cannot hold tmux's pane geometry, copy mode or mouse
//! routing. This arm opens the reader over a live source, proves the keyboard
//! stays with the source while the wheel scrolls the reader, and proves the
//! toggle, the retarget and the source-death close. The wheel fixtures install
//! the no-select command the launch asserts; its byte-exact argv is pinned
//! beside the code in `src/l2_model/session_tmux.rs`, so a drift in that pin is where
//! the spelling breaks first.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::Runner;
use super::cli::ae;
use super::phase2::{run_tmux, tmux_present};

/// A tmux client under load can take seconds to attach and render; these polls
/// await an external process, they are not speed assertions.
const PATIENCE: Duration = Duration::from_mins(1);

/// A scratch dir short enough to hold a socket path (`sun_path`).
fn scratch(tag: &str) -> PathBuf {
    super::cli::OwnedScratch::root("reader", tag).keep()
}

/// Kill the arm's server and remove its scratch whatever ended the arm.
struct Cleanup {
    socket: PathBuf,
    scratch: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let listed = std::slice::from_ref(&self.socket);
        if super::parity::capture::raw::kill_servers_under(&self.scratch, listed) {
            let _ = fs::remove_dir_all(&self.scratch);
        }
    }
}

/// One tmux call on the arm's server, from the arm's own directory.
fn tmux(socket: &Path, dir: &Path, words: &[&str]) -> (bool, String) {
    let _ = fs::create_dir_all(dir);
    let mut args = vec!["-S".to_owned(), socket.display().to_string()];
    args.extend(words.iter().map(|word| (*word).to_owned()));
    run_tmux(&args, dir)
}

/// Poll `read` until it answers something `settled` accepts.
fn wait_for(
    what: &str,
    mut read: impl FnMut() -> String,
    settled: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + PATIENCE;
    let mut last = String::new();
    while Instant::now() < deadline {
        last = read();
        if settled(&last) {
            return last;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what} never settled; tmux last said {last:?}");
}

/// The reader verb, resolved through the caller PANE (`$TMUX_PANE`).
fn reader_from_pane(socket: &Path, pane: &str) -> Runner {
    let mut runner = ae();
    runner
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", socket)
        .env("TMUX", format!("{},1,0", socket.display()))
        .env("TMUX_PANE", pane);
    runner.arg("_reader");
    runner
}

/// The reader verb, resolved through the CLIENT the binding captured.
fn reader_from_client(socket: &Path, client: &str) -> Runner {
    let mut runner = ae();
    runner
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", socket)
        .env("TMUX", format!("{},1,0", socket.display()));
    runner.arg("_reader").arg("--client").arg(client);
    runner
}

/// `pane_id|top|active|mode|reader_src`, one per pane of the session, in order.
fn panes(socket: &Path, dir: &Path) -> Vec<(String, i64, String, String, String)> {
    let (ok, out) = tmux(
        socket,
        dir,
        &[
            "list-panes",
            "-t",
            "s",
            "-F",
            "#{pane_id}|#{pane_top}|#{pane_active}|#{pane_in_mode}|#{@ae_reader_src}",
        ],
    );
    assert!(ok, "list-panes: {out}");
    out.lines()
        .filter_map(|line| {
            let mut fields = line.split('|');
            Some((
                fields.next()?.to_owned(),
                fields.next()?.parse().ok()?,
                fields.next()?.to_owned(),
                fields.next()?.to_owned(),
                fields.next().unwrap_or_default().to_owned(),
            ))
        })
        .collect()
}

/// The pane marked as the window's reader, if any.
fn reader_pane(socket: &Path, dir: &Path) -> Option<(String, i64, String, String, String)> {
    let mut readers = panes(socket, dir)
        .into_iter()
        .filter(|row| !row.4.is_empty());
    let first = readers.next()?;
    assert!(
        readers.next().is_none(),
        "one reader per window, never two; tmux says {:?}",
        panes(socket, dir)
    );
    Some(first)
}

/// The session, its source pane and a producer that keeps the pane busy and
/// then serves typed lines on its own tty.
fn stage_source(socket: &Path, dir: &Path) -> String {
    assert!(
        tmux(
            socket,
            dir,
            &["new-session", "-d", "-s", "s", "-x", "100", "-y", "30"]
        )
        .0
    );
    let (ok, out) = tmux(socket, dir, &["list-panes", "-t", "s", "-F", "#{pane_id}"]);
    assert!(ok, "the source pane: {out}");
    let source = out.trim().to_owned();
    assert!(
        tmux(
            socket,
            dir,
            &[
                "respawn-pane",
                "-k",
                "-t",
                &source,
                "/bin/sh",
                "-c",
                "seq 1 400; echo READY; while read l; do echo GOT:$l; done",
            ],
        )
        .0,
        "the source producer"
    );
    source
}

/// A real nested CLIENT: a second session whose pane runs an attach to `s`, so
/// the terminal input the arm injects is a client's own input.
fn stage_client(socket: &Path, dir: &Path) -> (String, String) {
    let attach = format!(
        "exec env -u TMUX tmux -u -S {} attach -t s",
        socket.display()
    );
    assert!(
        tmux(
            socket,
            dir,
            &[
                "new-session",
                "-d",
                "-s",
                "viewer",
                "-x",
                "100",
                "-y",
                "30",
                &attach,
            ],
        )
        .0,
        "the nested client"
    );
    let pane = wait_for(
        "the viewer pane",
        || {
            tmux(
                socket,
                dir,
                &["display-message", "-p", "-t", "viewer", "#{pane_id}"],
            )
            .1
        },
        |out| out.trim().starts_with('%'),
    )
    .trim()
    .to_owned();
    let client = wait_for(
        "an attached client",
        || {
            tmux(
                socket,
                dir,
                &["list-clients", "-F", "#{client_name}|#{client_session}"],
            )
            .1
        },
        |out| out.lines().any(|line| line.ends_with("|s")),
    )
    .lines()
    .find(|line| line.ends_with("|s"))
    .map(|line| line.split('|').next().unwrap_or_default().to_owned())
    .unwrap_or_default();
    assert!(client.starts_with('/'), "a client tty name: {client}");
    (pane, client)
}

/// Install the no-select mode-table wheel map the launch asserts. Same command
/// the unit pin in `src/l2_model/session_tmux.rs` fixes.
fn install_wheel_map(socket: &Path, dir: &Path) {
    for (table, key, direction) in [
        ("copy-mode", "WheelUpPane", "scroll-up"),
        ("copy-mode", "WheelDownPane", "scroll-down"),
        ("copy-mode-vi", "WheelUpPane", "scroll-up"),
        ("copy-mode-vi", "WheelDownPane", "scroll-down"),
    ] {
        assert!(
            tmux(
                socket,
                dir,
                &[
                    "bind-key",
                    "-T",
                    table,
                    key,
                    "send-keys",
                    "-X",
                    "-N",
                    "5",
                    direction,
                ],
            )
            .0,
            "the {table} {key} map"
        );
    }
}

#[test]
fn the_toggle_opens_one_reader_above_the_source_and_a_second_call_closes_it() {
    let scratch = scratch("toggle");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the reader toggle cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);

    let out = reader_from_pane(&socket, &source)
        .output()
        .expect("the ae binary should run");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");

    let rows = panes(&socket, &scratch);
    assert_eq!(rows.len(), 2, "the source plus one reader: {rows:?}");
    let (_reader, top, active, mode, marked) =
        reader_pane(&socket, &scratch).expect("a reader pane");
    let (_, source_top, source_active, _, _) = rows
        .iter()
        .find(|row| row.0 == source)
        .expect("the source pane");
    assert_eq!(marked, source, "the reader names its source");
    assert!(top < *source_top, "the reader sits above its source");
    assert_eq!(mode, "1", "the reader shows the history in copy mode");
    assert_eq!(active, "0", "the reader never takes the keyboard");
    assert_eq!(source_active, "1", "the source keeps the keyboard");

    let out = reader_from_pane(&socket, &source)
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(0), "the second toggle closes");
    assert!(
        reader_pane(&socket, &scratch).is_none(),
        "the reader is gone"
    );
    assert_eq!(
        panes(&socket, &scratch).len(),
        1,
        "the source alone remains"
    );
}

#[test]
fn a_reader_retargets_one_per_window_and_never_stacks() {
    let scratch = scratch("retarget");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the reader toggle cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    let (ok, out) = tmux(
        &socket,
        &scratch,
        &[
            "split-window",
            "-v",
            "-d",
            "-t",
            &source,
            "-P",
            "-F",
            "#{pane_id}",
        ],
    );
    assert!(ok, "the second source: {out}");
    let second = out.trim().to_owned();

    for (index, target) in [&source, &second].iter().enumerate() {
        let out = reader_from_pane(&socket, target)
            .output()
            .expect("the ae binary should run");
        assert_eq!(
            out.status.code(),
            Some(0),
            "open {index}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let (_, _, _, mode, marked) =
            reader_pane(&socket, &scratch).expect("exactly one reader in the window");
        assert_eq!(mode, "1");
        assert_eq!(&marked, *target, "the reader follows the calling source");
    }
    assert_eq!(
        panes(&socket, &scratch).len(),
        3,
        "source, second, one reader"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real client rig proves the wheel and the typing together, which is the whole ask"
)]
fn the_wheel_scrolls_the_reader_and_typing_reaches_the_source() {
    let scratch = scratch("wheel");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the reader wheel cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    let (viewer, client) = stage_client(&socket, &scratch);
    install_wheel_map(&socket, &scratch);
    assert!(
        tmux(&socket, &scratch, &["set-option", "-t", "s", "mouse", "on"]).0,
        "mouse on, as a launch sets it"
    );
    wait_for(
        "the source producer to reach its read loop",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", &source]).1,
        |out| out.contains("READY"),
    );

    let out = reader_from_client(&socket, &client)
        .output()
        .expect("the ae binary should run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (reader, _, _, mode, _) = reader_pane(&socket, &scratch).expect("a reader pane");
    assert_eq!(mode, "1");
    let (top, left, height, width) = {
        let (ok, out) = tmux(
            &socket,
            &scratch,
            &[
                "list-panes",
                "-t",
                "s",
                "-F",
                "#{pane_id}|#{pane_top}|#{pane_left}|#{pane_height}|#{pane_width}",
            ],
        );
        assert!(ok, "reader geometry: {out}");
        let fields: Vec<i64> = out
            .lines()
            .find(|line| line.starts_with(&format!("{reader}|")))
            .expect("the reader's geometry")
            .split('|')
            .skip(1)
            .map(|field| field.parse().unwrap_or_default())
            .collect();
        (fields[0], fields[1], fields[2], fields[3])
    };
    let x = left + (width / 2) + 1;
    let y = top + (height / 2) + 1;
    let wheel = format!("\u{1b}[<64;{x};{y}M");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", &viewer, "-l", &wheel]
        )
        .0,
        "the wheel over the reader"
    );
    wait_for(
        "the reader to scroll",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-t", &reader, "#{scroll_position}"],
            )
            .1
        },
        |out| out.trim().parse::<i64>().is_ok_and(|scroll| scroll > 0),
    );
    let (_, _, source_active, _, _) = panes(&socket, &scratch)
        .into_iter()
        .find(|row| row.0 == source)
        .expect("the source pane");
    assert_eq!(source_active, "1", "the wheel never moves the keyboard");

    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", &viewer, "-l", "hello"]
        )
        .0,
        "typing into the client"
    );
    assert!(
        tmux(&socket, &scratch, &["send-keys", "-t", &viewer, "Enter"]).0,
        "the submit key"
    );
    wait_for(
        "the source to read the typed line",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", &source]).1,
        |out| out.contains("GOT:hello"),
    );
    let (_, _, _, mode, _) = reader_pane(&socket, &scratch).expect("the reader still open");
    assert_eq!(mode, "1", "the reader survived the typing");
}

#[test]
fn a_tail_the_reader_does_not_own_is_a_usage_error() {
    // Parsed before any tmux read, so the hermetic runner is enough: a foreign
    // flag with an operand and a bare --client are both refused, never taken
    // as a client name.
    for tail in [&["--bogus", "x"][..], &["--client"][..], &["extra"][..]] {
        let out = ae()
            .arg("_reader")
            .args(tail)
            .output()
            .expect("the ae binary should run");
        assert_eq!(
            out.status.code(),
            Some(2),
            "{tail:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn the_reader_toggles_off_from_its_own_pane_and_an_unstampable_split_is_undone() {
    let scratch = scratch("selftoggle");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the reader self-close cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    let out = reader_from_pane(&socket, &source)
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(0));
    let (reader, _, _, mode, _) = reader_pane(&socket, &scratch).expect("a reader pane");
    assert_eq!(mode, "1");

    // The human clicked into the reader and pressed the key: the calling pane
    // IS the window's reader, so the toggle closes it like any other press.
    let out = reader_from_pane(&socket, &reader)
        .output()
        .expect("the ae binary should run");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "nothing on stderr: {stderr}");
    let rows = panes(&socket, &scratch);
    assert_eq!(rows.len(), 1, "the reader alone closed: {rows:?}");
    assert_eq!(rows[0].0, source, "the source is the window's only pane");
    assert_eq!(rows[0].2, "1", "the source keeps the keyboard");

    // Kill every new pane right after its split, so the reader's stamp cannot
    // land. The toggle never guesses an unstamped pane, so the refusal is the
    // only honest answer and no stray pane may survive it.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-hook", "-g", "after-split-window", "kill-pane"]
        )
        .0,
        "the stamp-failure hook"
    );
    let out = reader_from_pane(&socket, &source)
        .output()
        .expect("the ae binary should run");
    assert_eq!(
        out.status.code(),
        Some(1),
        "a reader that cannot be stamped is a refusal: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = panes(&socket, &scratch);
    assert_eq!(rows.len(), 1, "no unstamped stray pane: {rows:?}");
    assert_eq!(rows[0].0, source);
}

#[test]
fn a_dead_source_leaves_a_reader_the_toggle_still_closes() {
    let scratch = scratch("dead");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the dead-source close cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    // A THIRD pane shares the window, so the toggle can be called from a pane
    // that is neither the reader nor its source — live when the source is not,
    // which is the arm that closes a reader whose source is gone.
    let split = [
        "split-window",
        "-v",
        "-d",
        "-t",
        &source,
        "-P",
        "-F",
        "#{pane_id}",
    ];
    let (_, out) = tmux(&socket, &scratch, &split);
    let third = out.trim().to_owned();
    let out = reader_from_pane(&socket, &source)
        .output()
        .expect("the ae binary should run");
    assert_eq!(out.status.code(), Some(0));
    let (_reader, _, _, mode, _) = reader_pane(&socket, &scratch).expect("a reader pane");
    assert_eq!(mode, "1");

    assert!(
        tmux(&socket, &scratch, &["kill-pane", "-t", &source]).0,
        "the source dies"
    );
    let (_, _, _, mode, marked) =
        reader_pane(&socket, &scratch).expect("the frozen reader survives its source");
    assert_eq!(mode, "1", "the snapshot is still shown");
    assert_eq!(marked, source, "its stamp is inert data, not a lookup");

    let out = reader_from_pane(&socket, &third)
        .output()
        .expect("the ae binary should run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "the toggle closes the stale reader: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = panes(&socket, &scratch);
    assert_eq!(
        rows.len(),
        1,
        "no new reader replaces the stale one: {rows:?}"
    );
    assert_eq!(
        rows[0].0, third,
        "the calling pane is the one that survives"
    );
}

#[test]
fn doctor_names_the_mode_table_wheel_bindings_it_expects() {
    let scratch = scratch("doctor");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the doctor row cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let _source = stage_source(&socket, &scratch);

    let out = ae()
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &socket)
        .arg("doctor")
        .output()
        .expect("the ae binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        stdout.contains("copy-mode WheelUpPane"),
        "a server whose copy-mode wheels are still stock NAMES the entry: {stdout}"
    );
    assert!(
        stdout.contains("copy-mode-vi WheelUpPane"),
        "the vi table is judged too, or a one-table defect passes: {stdout}"
    );

    install_wheel_map(&socket, &scratch);
    let out = ae()
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &socket)
        .arg("doctor")
        .output()
        .expect("the ae binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        !stdout.contains("copy-mode WheelUpPane") && !stdout.contains("copy-mode-vi WheelUpPane"),
        "the asserted map clears both mode-table entries: {stdout}"
    );
}

const CONSOLE_ID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";

/// `pane_id|stamp|dead` of every pane of session `s` that carries a console stamp.
fn consoles(socket: &Path, dir: &Path) -> Vec<String> {
    let format = "#{pane_id}|#{@ae_console}|#{pane_dead}";
    let (ok, out) = tmux(socket, dir, &["list-panes", "-s", "-t", "s", "-F", format]);
    assert!(ok, "list-panes: {out}");
    let stamped = out.lines().filter(|line| !line.contains("||"));
    stamped.map(str::to_owned).collect()
}

#[test]
fn a_console_opens_only_for_the_stamped_id_and_one_that_dies_at_once_keeps_its_pane() {
    let scratch = scratch("console");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the console toggle cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    let dir = scratch.join("sessions").join("s");
    fs::create_dir_all(&dir).expect("session dir");
    let meta = |id: &str| {
        let body = format!("schema=2\nsession_id={id}\nlayout=lead-pair\nseat.main=lead\n");
        fs::write(dir.join("meta"), body).expect("meta");
    };
    let toggle = || {
        let mut runner = ae();
        runner
            .env("AE_HOME", &scratch)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &socket)
            .env("TMUX", format!("{},1,0", socket.display()))
            .env("TMUX_PANE", &source);
        runner.arg("_console").output().expect("the ae binary runs")
    };
    let set = |words: &[&str]| assert!(tmux(&socket, &scratch, words).0, "{words:?}");
    set(&["set-option", "-t", "s", "@ae_session_uuid", CONSOLE_ID]);
    // The toggle restamps the attach hook through the lead pane, so the rig
    // names its source pane as the session's main; exit and oracle unchanged.
    set(&["set-option", "-t", "s", "@ae_main_pane", source.as_str()]);

    meta("0199c0de-bbbb-4890-abcd-ef0123456789");
    assert_eq!(toggle().status.code(), Some(1), "another meta id refuses");
    assert!(consoles(&socket, &scratch).is_empty(), "and starts nothing");

    // The console finds no session once its window exists, so it exits before
    // a slow `new-window` returns: the stamp and `remain-on-exit` must already
    // be on the shell the window started as.
    meta(CONSOLE_ID);
    let hook = format!(
        "run-shell \"rm -f {}; sleep 1\"",
        dir.join("meta").display()
    );
    set(&["set-hook", "-g", "after-new-window", &hook]);
    let out = toggle();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let read = || consoles(&socket, &scratch).join("\n");
    let kept = wait_for("the dead console", read, |rows| rows.ends_with("|1"));
    assert!(kept.contains(&format!("|{CONSOLE_ID}|1")), "{kept}");
}

#[test]
fn the_jump_key_goes_only_to_a_lead_pane_this_session_still_holds() {
    let scratch = scratch("jump");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the jump key cannot be proven");
    }
    let socket = scratch.join("sock");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let source = stage_source(&socket, &scratch);
    let set = |words: &[&str]| assert!(tmux(&socket, &scratch, words).0, "{words:?}");
    // Exact session targets: a bare `s` also matches a window named `sh`.
    let pane_of = |session: &str| {
        let target = format!("={session}:");
        let words = ["display-message", "-p", "-t", &target, "#{pane_id}"];
        tmux(&socket, &scratch, &words).1.trim().to_owned()
    };
    // A pane on this server that is not this session's, and a second window
    // in this one, so a jump has somewhere to go.
    set(&["new-session", "-d", "-s", "t", "-x", "100", "-y", "30"]);
    let foreign = pane_of("t");
    set(&["new-window", "-t", "s:"]);
    let second = pane_of("s");
    assert_ne!(second, source);
    let jump = || {
        let mut runner = ae();
        runner
            .env("AE_HOME", &scratch)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &socket)
            .env("TMUX", format!("{},1,0", socket.display()))
            .env("TMUX_PANE", &source)
            .args(["_console", "--jump"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = runner.spawn().expect("the ae binary runs");
        super::cli::bounded(child, Duration::from_secs(30)).expect("the jump exits within 30 s")
    };
    // The recorded lead pane must be one this session holds: another
    // session's pane, or one that no longer exists, is refused by name and
    // moves nothing.
    for stale in [foreign.as_str(), "%99999"] {
        set(&["set-option", "-t", "=s:", "@ae_main_pane", stale]);
        let held = ["show-options", "-t", "=s:", "-qv", "@ae_main_pane"];
        assert_eq!(
            tmux(&socket, &scratch, &held).1.trim(),
            stale,
            "the option landed"
        );
        let out = jump();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(1), "{stale}: {stderr}");
        assert!(
            stderr.contains("no lead pane to jump to"),
            "{stale}: {stderr}"
        );
        assert_eq!(pane_of("s"), second, "{stale} moved the window");
    }
    set(&["set-option", "-t", "=s:", "@ae_main_pane", &source]);
    let out = jump();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert_eq!(pane_of("s"), source, "the lead pane is selected");
}
