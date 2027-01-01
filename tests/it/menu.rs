//! The fleet picker against a REAL tmux server.
//!
//! A pure argv assertion cannot hold tmux's format timing or client focus. This
//! arm draws the menu, chooses rows, and proves both the ordinary lead-pane jump
//! and the execution-time guard when that pane moves or vanishes.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::tmux::{PickerPane, PickerSession, display_menu_for_client_args};

use super::cli::{OwnedChild, ae, helper_by_name};
use super::phase2::{run_tmux, tmux_present};
use super::support::{PANE_WAIT, SETUP_WAIT, observe, seat_recorded, try_first_pane};

/// How long a poll waits for tmux (or a child process) to catch up before the
/// arm fails. These polls await an external process, they are not speed
/// assertions: the deadline has to outlast a fully loaded parallel gate, where
/// a tmux client can take many seconds to get scheduled and render. A client
/// that never renders still fails the arm — it just gets a fair chance first.
const PATIENCE: Duration = Duration::from_mins(1);

/// A scratch dir short enough to hold a socket path — `sun_path` is 104 bytes
/// on macOS and the usual temp dir eats most of it.
fn scratch(tag: &str) -> PathBuf {
    super::cli::OwnedScratch::root("menu", tag).keep()
}

/// Kill the arm's server and remove its scratch WHATEVER ended the arm — a
/// failed assertion included, so one failure leaves no server behind. A server
/// that survives keeps the scratch, which the lane reaper retries.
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

/// A socket the kill cannot end — here one tmux cannot even talk to — keeps
/// the scratch, so a live server is never unlinked out of the reaper's reach.
#[test]
fn a_server_the_cleanup_cannot_kill_keeps_its_scratch() {
    let root = scratch("kill-fail");
    let socket = root.join("s");
    let bound = std::os::unix::net::UnixDatagram::bind(&socket).expect("a foreign socket");
    drop(Cleanup {
        socket: socket.clone(),
        scratch: root.clone(),
    });
    let kept = fs::remove_file(&socket).is_ok();
    drop(bound);
    let _ = fs::remove_dir_all(&root);
    assert!(kept, "the cleanup removed a socket it could not kill");
}

/// One tmux call on the arm's server, from its own directory so two threads
/// never write each other's capture files.
fn tmux(socket: &Path, dir: &Path, words: &[&str]) -> (bool, String) {
    let _ = fs::create_dir_all(dir);
    let mut args = vec!["-S".to_owned(), socket.display().to_string()];
    args.extend(words.iter().map(|word| (*word).to_owned()));
    run_tmux(&args, dir)
}

/// `kill-server` can return while the old server still accepts a client. Only
/// that client's exact shutdown refusal is retryable; every other setup error
/// fails immediately, with the tmux diagnostics the ordinary helper discards.
fn replace_server(socket: &Path, dir: &Path, name: &str) {
    // A client reaching a killed server's path can hang until that server's
    // stalled pane child exits, so the replacement starts on a new path entry.
    if tmux(socket, dir, &["kill-server"]).0 {
        let _ = fs::remove_file(socket);
    }
    let args = [
        "-S",
        &socket.display().to_string(),
        "new-session",
        "-d",
        "-s",
        name,
    ]
    .map(str::to_owned);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let output = super::phase2::capture_tmux(&args, dir);
        if output.succeeded {
            return;
        }
        assert!(
            output.stderr.trim() == "server exited unexpectedly" && Instant::now() < deadline,
            "replacement new-session failed: status={}; stdout={:?}; stderr={:?}",
            output.status,
            output.stdout,
            output.stderr,
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the real server under test supports mouse-driven menus.
fn menu_mouse(socket: &Path) -> bool {
    ae::transport::observe_tmux_floor(&ServerId::Selected(Selector::Socket(socket.to_path_buf())))
        .menu_mouse()
}

/// Whether a capture contains the stable fleet-picker title stem.
fn picker_is_open(text: &str) -> bool {
    text.contains("ae session —")
}

/// Poll `read` until it answers something `settled` accepts, or fail saying
/// what it last answered.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MenuGeometry {
    left: usize,
    right: usize,
}

#[derive(Debug)]
struct DirectMenu {
    geometry: MenuGeometry,
    raw: Vec<u8>,
}

#[derive(Debug)]
struct MenuTitle {
    row: usize,
    left: usize,
    text: String,
}

/// Read the direct terminal's ANSI cursor positions for the menu whose title
/// carries `needle`, rather than an outer tmux pane capture which can clip a
/// nested client's menu at a pane border. The settings menu and the quota
/// dialog share the parser; only the title needle differs.
fn direct_menu_geometry(bytes: &[u8], needle: &str) -> Option<MenuGeometry> {
    let mut index = 0;
    let mut row = 0;
    let mut column = 0;
    let mut title: Option<MenuTitle> = None;
    while index < bytes.len() {
        match bytes[index] {
            b'\x1b' => {
                index = consume_terminal_escape(bytes, index, &mut row, &mut column);
            }
            b'\r' => {
                column = 0;
                index += 1;
            }
            b'\n' => {
                row = row.saturating_add(1);
                index += 1;
            }
            byte if byte.is_ascii_control() => index += 1,
            _ => {
                let Some((character, length)) = terminal_character(&bytes[index..]) else {
                    index += 1;
                    continue;
                };
                if matches!(character, '╭' | '┌') {
                    title = Some(MenuTitle {
                        row,
                        left: column,
                        text: character.to_string(),
                    });
                } else if let Some(current) = title.as_mut() {
                    if current.row == row {
                        current.text.push(character);
                        if matches!(character, '╮' | '┐') && current.text.contains(needle) {
                            return Some(MenuGeometry {
                                left: current.left,
                                right: column,
                            });
                        }
                    } else {
                        title = None;
                    }
                }
                column = column.saturating_add(1);
                index += length;
            }
        }
    }
    None
}

fn direct_settings_geometry(bytes: &[u8]) -> Option<MenuGeometry> {
    direct_menu_geometry(bytes, "settings")
}

fn direct_dialog_geometry(bytes: &[u8]) -> Option<MenuGeometry> {
    direct_menu_geometry(bytes, "Client quotas")
}

fn terminal_character(bytes: &[u8]) -> Option<(char, usize)> {
    let width = match *bytes.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let text = std::str::from_utf8(bytes.get(..width)?).ok()?;
    let character = text.chars().next()?;
    Some((character, character.len_utf8()))
}

fn consume_terminal_escape(
    bytes: &[u8],
    start: usize,
    row: &mut usize,
    column: &mut usize,
) -> usize {
    let Some(kind) = bytes.get(start + 1) else {
        return bytes.len();
    };
    match kind {
        b'[' => consume_csi(bytes, start, row, column),
        b']' => consume_osc(bytes, start),
        _ => start.saturating_add(3).min(bytes.len()),
    }
}

fn consume_csi(bytes: &[u8], start: usize, row: &mut usize, column: &mut usize) -> usize {
    let mut end = start.saturating_add(2);
    while let Some(byte) = bytes.get(end) {
        if (0x40..=0x7e).contains(byte) {
            break;
        }
        end += 1;
    }
    let Some(command) = bytes.get(end) else {
        return bytes.len();
    };
    let values = csi_values(&bytes[start + 2..end]);
    match *command {
        b'H' | b'f' => {
            *row = csi_value(&values, 0).saturating_sub(1);
            *column = csi_value(&values, 1).saturating_sub(1);
        }
        b'G' | b'`' => *column = csi_value(&values, 0).saturating_sub(1),
        b'd' => *row = csi_value(&values, 0).saturating_sub(1),
        b'A' => *row = row.saturating_sub(csi_value(&values, 0)),
        b'B' => *row = row.saturating_add(csi_value(&values, 0)),
        b'C' => *column = column.saturating_add(csi_value(&values, 0)),
        b'D' => *column = column.saturating_sub(csi_value(&values, 0)),
        _ => {}
    }
    end.saturating_add(1)
}

fn consume_osc(bytes: &[u8], start: usize) -> usize {
    let mut index = start.saturating_add(2);
    while let Some(byte) = bytes.get(index) {
        if *byte == b'\x07' {
            return index.saturating_add(1);
        }
        if *byte == b'\x1b' && bytes.get(index + 1) == Some(&b'\\') {
            return index.saturating_add(2);
        }
        index += 1;
    }
    bytes.len()
}

fn csi_values(bytes: &[u8]) -> Vec<usize> {
    bytes
        .split(|byte| *byte == b';')
        .map(|field| {
            let digits =
                field
                    .iter()
                    .copied()
                    .filter(u8::is_ascii_digit)
                    .fold(0_usize, |value, digit| {
                        value
                            .saturating_mul(10)
                            .saturating_add(usize::from(digit - b'0'))
                    });
            if digits == 0 { 1 } else { digits }
        })
        .collect()
}

fn csi_value(values: &[usize], index: usize) -> usize {
    values.get(index).copied().unwrap_or(1)
}

#[test]
fn direct_settings_geometry_survives_every_partial_terminal_tail() {
    let mut record = b"\x1b[30;26H".to_vec();
    record.extend_from_slice("╭─ae settings─╮".as_bytes());
    let expected = MenuGeometry {
        left: 25,
        right: 39,
    };
    assert_eq!(direct_settings_geometry(&record), Some(expected));

    let suffixes: [(&str, &[u8]); 5] = [
        ("ASCII", b"A"),
        ("two-byte scalar", "¢".as_bytes()),
        ("three-byte scalar", "╯".as_bytes()),
        ("four-byte scalar", "😀".as_bytes()),
        ("incomplete CSI", b"\x1b[38;2;"),
    ];
    let mut failures = Vec::new();
    for (kind, suffix) in suffixes {
        for end in 1..=suffix.len() {
            let mut partial = record.clone();
            partial.extend_from_slice(&suffix[..end]);
            if direct_settings_geometry(&partial) != Some(expected) {
                failures.push(format!("{kind}: {suffix:?} through byte {end}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "terminal tails lost geometry: {failures:?}"
    );
}

/// The two sessions the arm needs, a real client watching one of them, and the
/// ids of the panes the picker will target.
struct Staged {
    ids: Vec<String>,
    hub_id: String,
    client: String,
    other_client: String,
    home_pane: String,
}

fn stage(socket: &Path, main: &Path) -> Staged {
    // The session the picker jumps INTO, and the one the client starts in, so
    // "it switched" is observable rather than assumed.
    for words in [
        &["new-session", "-d", "-s", "hub", "-x", "80", "-y", "24"][..],
        &["split-window", "-t", "hub"][..],
        &["new-session", "-d", "-s", "home", "-x", "80", "-y", "24"][..],
    ] {
        assert!(tmux(socket, main, words).0, "setting up: {words:?}");
    }
    // A real CLIENT, whose terminal is another pane on the same server: a menu
    // is drawn on a client, and there is no client without a terminal.
    let attach = format!(
        "exec env -u TMUX tmux -u -S {} attach -t home",
        socket.display()
    );
    for viewer in ["viewer", "other-viewer"] {
        assert!(
            tmux(
                socket,
                main,
                &[
                    "new-session",
                    "-d",
                    "-s",
                    viewer,
                    "-x",
                    "140",
                    "-y",
                    "40",
                    &attach,
                ],
            )
            .0,
            "the nested client in {viewer}"
        );
    }
    let client = client_in(socket, main, "viewer");
    let other_client = client_in(socket, main, "other-viewer");
    // BY NAME: two `|home|` rows alone do not say whose they are.
    let clients = wait_for(
        "two clients on one pane",
        || {
            tmux(
                socket,
                main,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| {
            [&client, &other_client].iter().all(|name| {
                seen.lines()
                    .any(|line| line.starts_with(&format!("{name}|home|")))
            })
        },
    );
    let home_pane = clients
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{client}|home|")))
        .unwrap_or_else(|| panic!("the clicked client row: {clients}"))
        .to_owned();
    assert!(
        clients.contains(&format!("{other_client}|home|{home_pane}")),
        "both clients must watch the SAME pane: {clients}"
    );

    let panes = observe(
        |args| tmux(socket, main, args),
        &["list-panes", "-t", "hub", "-F", "#{pane_id}"],
        Instant::now() + SETUP_WAIT,
        |panes| panes.lines().count() == 2,
    );
    let ids: Vec<String> = panes.lines().map(|line| line.trim().to_owned()).collect();
    assert_eq!(ids.len(), 2, "two panes in hub: {panes:?}");
    let hub_id = tmux(
        socket,
        main,
        &["display-message", "-p", "-t", "hub", "#{session_id}"],
    )
    .1
    .trim()
    .to_owned();
    assert!(hub_id.starts_with('$'), "{hub_id:?}");

    Staged {
        ids,
        hub_id,
        client,
        other_client,
        home_pane,
    }
}

/// The menu the picker builds, as the argv that draws it on `socket`.
///
/// `opened` is the client's resolved current session, the one whose roster the
/// picker expands — `None` when the client views a session this fixture does
/// not list, so no roster expands.
fn picker_argv(socket: &Path, staged: &Staged, opened: Option<&str>) -> Vec<String> {
    picker_argv_with(
        socket,
        staged,
        opened,
        format!(
            "v1;{};60;lead:fable5:working:{};builder:gpt56sol:done:{};gone:gpt56luna:dead:",
            ae::time::Timestamp::now().epoch(),
            staged.ids[0],
            staged.ids[1],
        ),
    )
}

/// `picker_argv` with the watchdog fact spelled out, for a draw that is about
/// what the fact's own cells render as.
fn picker_argv_with(
    socket: &Path,
    staged: &Staged,
    opened: Option<&str>,
    agents: String,
) -> Vec<String> {
    let sessions = [PickerSession {
        name: "hub".to_owned(),
        id: staged.hub_id.clone(),
        rank: 0,
        glyph: "·".to_owned(),
        main_pane: staged.ids[0].clone(),
        branch: "menu-fix".to_owned(),
        agents,
        activity: None,
        created_at: None,
        goal: "100% of #{everything} | don't stop".to_owned(),
    }];
    let panes = staged
        .ids
        .iter()
        .map(|pane| PickerPane {
            session_id: staged.hub_id.clone(),
            pane: pane.clone(),
        })
        .collect::<Vec<_>>();
    let menu = ae::orchestrator::menu_for_client_session(
        &sessions,
        &panes,
        true,
        &ae::theme::Palette::DARCULA,
        Some(&staged.client),
        opened,
    );
    let server = ServerId::Selected(Selector::Socket(socket.to_path_buf()));
    display_menu_for_client_args(
        &server,
        Some(&staged.client),
        &menu,
        ae::transport::observe_tmux_floor(&server).menu_mouse(),
    )
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real two-phase draw proves expanded roster navigation and its guarded fallback"
)]
fn agent_rows_draw_and_live_or_missing_rows_take_the_guarded_destination() {
    let scratch = scratch("agent-rows");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so agent-row navigation cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let staged = stage(&socket, &main);
    // The roster only expands under the client's CURRENT session, so the
    // client must view hub for hub's agent rows to draw at all.
    assert!(
        tmux(
            &socket,
            &main,
            &["switch-client", "-c", &staged.client, "-t", "hub"]
        )
        .0,
        "the client must view hub to draw its roster"
    );

    let builder_argv = picker_argv(&socket, &staged, Some(&staged.hub_id));
    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "agent rows",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |seen| picker_is_open(seen) && seen.contains("builder") && seen.contains("gone"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Home"]).0);
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Down"]).0);
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Down"]).0);
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Enter"]).0);
            seen
        });
        let (succeeded, _) = run_tmux(&builder_argv, &main);
        assert!(succeeded, "tmux refused agent-row menu");
        driver.join().expect("agent key driver")
    });
    assert!(drawn.contains("● lead"), "frozen working mark: {drawn}");
    assert!(
        drawn.contains("100% of #{everything}") && drawn.contains("donʼt stop"),
        "the expanded row draws its goal with the hash and percent intact: {drawn}"
    );
    let landed = wait_for(
        "builder pane",
        || {
            tmux(
                &socket,
                &main,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| seen.contains(&format!("{}|hub|{}", staged.client, staged.ids[1])),
    );
    assert!(landed.contains(&format!("{}|hub|{}", staged.client, staged.ids[1])));

    // The client still views hub, so its roster draws again for the fallback
    // row: an empty pane hint must land in the captured session and leave the
    // active pane alone rather than run the guarded tail.
    let missing_argv = picker_argv(&socket, &staged, Some(&staged.hub_id));
    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            wait_for(
                "missing agent row",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |seen| picker_is_open(seen) && seen.contains("gone"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Home"]).0);
            for _ in 0..3 {
                assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Down"]).0);
            }
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Enter"]).0);
        });
        let (succeeded, _) = run_tmux(&missing_argv, &main);
        assert!(succeeded, "tmux refused missing-row menu");
        driver.join().expect("missing-row key driver");
    });
    let landed = wait_for(
        "missing row session switch",
        || {
            tmux(
                &socket,
                &main,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| seen.contains(&format!("{}|hub|{}", staged.client, staged.ids[1])),
    );
    assert!(
        landed.contains(&format!("{}|hub|{}", staged.client, staged.ids[1])),
        "the empty pane hint lands in the captured session and leaves the guarded \
         pane untouched: {landed}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real tmux fixture and its picker rows"
)]
fn a_seven_line_client_draws_only_its_current_sessions_agents() {
    let scratch = scratch("short-agents");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so height degradation cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let staged = stage(&socket, &main);
    assert!(
        tmux(
            &socket,
            &main,
            &["resize-window", "-t", "viewer", "-x", "100", "-y", "7"]
        )
        .0
    );
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let snapshot = wait_for(
        "seven-line client snapshot",
        || {
            ae::transport::observe_picker_client_session(&server, &staged.client)
                .map(|client| format!("{}|{}|{}", client.session_id, client.height, client.width))
                .unwrap_or_default()
        },
        |seen| seen.split('|').nth(1) == Some("7"),
    );
    let mut snapshot_fields = snapshot.split('|');
    let home_id = snapshot_fields.next().unwrap_or_default().to_owned();
    let height = snapshot_fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or_default();
    let width = snapshot_fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or_default();
    let now = ae::time::Timestamp::now().epoch();
    let session = |name: &str, id: &str, prefix: &str| PickerSession {
        name: name.to_owned(),
        id: id.to_owned(),
        rank: 0,
        glyph: "·".to_owned(),
        main_pane: String::new(),
        branch: String::new(),
        agents: format!(
            "v1;{now};60;{prefix}0:p:working:;{prefix}1:p:working:;{prefix}2:p:working:"
        ),
        activity: None,
        created_at: None,
        goal: String::new(),
    };
    let sessions = [
        session("hub", &staged.hub_id, "hidden"),
        session("home", &home_id, "shown"),
    ];
    let menu = ae::orchestrator::menu_for_client_session_in(
        &sessions,
        &[],
        &[],
        true,
        &ae::theme::Palette::DARCULA,
        Some(&staged.client),
        Some(&home_id),
        None,
        ae::orchestrator::PickerBounds {
            height,
            width,
            now_epoch: now,
        },
        &ae::theme::FleetOrder::EMPTY,
    )
    .expect("seven rows is the accepted boundary");
    assert_eq!(menu.items.len(), 5, "five items plus two border rows");
    let argv = display_menu_for_client_args(&server, Some(&staged.client), &menu, false);
    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "short-client menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |seen| picker_is_open(seen) && seen.contains("shown2"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "q"]).0);
            seen
        });
        let (succeeded, _) = run_tmux(&argv, &main);
        assert!(succeeded, "exact fit must draw");
        driver.join().expect("short client driver")
    });
    assert!(drawn.contains("3 agents, 3 working"), "{drawn}");
    assert!(
        drawn.contains("shown0") && drawn.contains("shown2"),
        "{drawn}"
    );
    assert!(
        !drawn.contains("hidden0"),
        "other session stays collapsed: {drawn}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real watchdog lifecycle proves whole-fact replacement"
)]
fn watchdog_replaces_the_agent_fact_across_spawn_and_retire_then_unsets_it_on_stop() {
    let scratch = scratch("agent-fact-lifecycle");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the watchdog fact lifecycle cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_watchdog_picker_config(&project, &config, &scratch);
    let session = "factlife";
    launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    let meta_dir = root.join("sessions").join(session);
    let main_pane = tmux(
        &socket,
        &scratch,
        &[
            "show-options",
            "-qv",
            "-t",
            session,
            ae::theme::MAIN_PANE_OPTION,
        ],
    )
    .1
    .trim()
    .to_owned();
    assert!(
        main_pane.starts_with('%'),
        "launched main pane: {main_pane:?}"
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = ae::watchdog_lifecycle::run(
        &root,
        &[
            "start".to_owned(),
            session.to_owned(),
            "--".to_owned(),
            "--interval".to_owned(),
            "1".to_owned(),
            "--quiet-beat-ms".to_owned(),
            "10".to_owned(),
            "--tg-supervise-secs".to_owned(),
            "0".to_owned(),
        ],
        &mut out,
        &mut err,
    )
    .expect("watchdog start writes to buffers");
    assert_eq!(code, 0, "watchdog start: {}", String::from_utf8_lossy(&err));

    let read_fact = || {
        tmux(
            &socket,
            &scratch,
            &[
                "show-options",
                "-qv",
                "-t",
                session,
                ae::theme::AGENTS_OPTION,
            ],
        )
        .1
        .trim()
        .to_owned()
    };
    let initial = wait_for("initial agent fact", read_fact, |fact| {
        ae::tmux::parse_picker_agents(fact, ae::time::Timestamp::now().epoch())
            .is_some_and(|agents| agents.len() == 1 && agents[0].name == "lead")
    });
    assert!(initial.contains(";lead:idle:"), "initial fact: {initial}");
    assert_eq!(
        initial.split(';').nth(2),
        Some("1"),
        "fact carries this daemon's one-second cadence"
    );

    let spawned = ae()
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", &main_pane)
        .arg(ae::cli::SPAWN)
        .arg(&meta_dir)
        .args(["builder", "--using", "idle"])
        .output()
        .expect("spawn runs");
    assert_eq!(
        spawned.status.code(),
        Some(0),
        "spawn: stdout={} stderr={}",
        String::from_utf8_lossy(&spawned.stdout),
        String::from_utf8_lossy(&spawned.stderr)
    );
    let with_builder = wait_for("spawned agent fact", read_fact, |fact| {
        ae::tmux::parse_picker_agents(fact, ae::time::Timestamp::now().epoch()).is_some_and(
            |agents| agents.len() == 2 && agents[0].name == "lead" && agents[1].name == "builder",
        )
    });
    assert_eq!(
        with_builder.matches(";builder:").count(),
        1,
        "{with_builder}"
    );

    let retired = ae()
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", &main_pane)
        .arg(ae::cli::RETIRE)
        .arg(&meta_dir)
        .arg("builder")
        .output()
        .expect("retire runs");
    assert_eq!(
        retired.status.code(),
        Some(0),
        "retire: stdout={} stderr={}",
        String::from_utf8_lossy(&retired.stdout),
        String::from_utf8_lossy(&retired.stderr)
    );
    let after_retire = wait_for("retired agent fact", read_fact, |fact| {
        ae::tmux::parse_picker_agents(fact, ae::time::Timestamp::now().epoch())
            .is_some_and(|agents| agents.len() == 1 && agents[0].name == "lead")
    });
    assert!(
        !after_retire.contains("builder"),
        "replaced fact: {after_retire}"
    );

    out.clear();
    err.clear();
    let code = ae::watchdog_lifecycle::run(
        &root,
        &["stop".to_owned(), session.to_owned()],
        &mut out,
        &mut err,
    )
    .expect("watchdog stop writes to buffers");
    assert_eq!(code, 0, "watchdog stop: {}", String::from_utf8_lossy(&err));
    assert!(read_fact().is_empty(), "watchdog stop unsets @ae_agents");
}

/// A v2 roster's model cells, drawn by a real tmux rather than asserted on the
/// argv ae hands it.
///
/// The unit pins hold the cell's shape; this holds that tmux ACCEPTS a menu
/// carrying it and draws those bytes — the half no argv assertion can reach.
/// Every value here is synthetic.
#[test]
fn a_v2_roster_draws_its_models_in_a_real_tmux_menu() {
    let scratch = scratch("models");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!(
            "tmux is not runnable here, so the picker's tmux-side claims cannot be proven; \
             install tmux or run this suite where one exists"
        );
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");

    let staged = stage(&socket, &main);
    // One observed seat with an effort, one observed seat without that carries
    // a drift mark, and one the watchdog never proved — which must fall back
    // to its declared profile.
    let fact = format!(
        "v2;{};60;lead:fable5:working:{}:cc:Fable 5.1:xhigh:;\
         builder:ds41:done:{}:oc:DeepSeek V4.1 Flash::!;\
         gone:gpt56luna:dead::cx:::",
        ae::time::Timestamp::now().epoch(),
        staged.ids[0],
        staged.ids[1],
    );
    let argv = picker_argv_with(&socket, &staged, Some(&staged.hub_id), fact);
    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "the model cells",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |seen| picker_is_open(seen) && seen.contains("Fable"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "q"]).0);
            seen
        });
        let (succeeded, _) = run_tmux(&argv, &main);
        assert!(succeeded, "tmux refused a v2 roster menu: {argv:?}");
        driver.join().expect("the key driver")
    });
    assert!(
        drawn.contains("cc Fable 5.1        xhigh"),
        "an observed seat draws client, model and effort in shared columns: {drawn}"
    );
    assert!(
        drawn.contains("oc DeepSeek V4.1 …!"),
        "a drifting seat draws the mark glued to its model: {drawn}"
    );
    assert!(
        drawn.contains("cx ~gpt56luna"),
        "an unproven seat names its DECLARED profile: {drawn}"
    );
}

#[test]
fn the_menu_ae_builds_draws_on_a_real_server_and_its_rows_land_the_client() {
    let scratch = scratch("draw");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!(
            "tmux is not runnable here, so the picker's tmux-side claims cannot be proven; \
             install tmux or run this suite where one exists"
        );
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");

    let staged = stage(&socket, &main);
    let argv = picker_argv(&socket, &staged, None);

    // `display-menu` holds its client until the menu closes, so the keys come
    // from a second thread while this one waits on tmux.
    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "the menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                picker_is_open,
            );
            // One row, one action: the session drops straight into its lead.
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "1"]).0);
            seen
        });
        let (succeeded, _) = run_tmux(&argv, &main);
        assert!(succeeded, "tmux refused the argv ae builds: {argv:?}");
        driver.join().expect("the key driver")
    });

    // What tmux DREW, which is the half no argv assertion can hold.
    assert!(
        drawn.contains("ae session — 1 running · 0 need you — prefix a"),
        "the drawn picker title carries the stable stem: {drawn}"
    );
    assert!(
        drawn.contains("3 agents, 1 working"),
        "the client views home, which this menu does not list, so no roster \
         expands and the row carries its summary: {drawn}"
    );
    // …and where the row LANDED the client.
    let landed = wait_for(
        "the jump",
        || {
            tmux(
                &socket,
                &main,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| seen.contains("hub|"),
    );
    assert!(
        landed.contains(&format!("{}|hub|{}", staged.client, staged.ids[0])),
        "the client should sit in the lead pane {}: {landed:?}",
        staged.ids[0]
    );
    assert!(
        landed.contains(&format!(
            "{}|home|{}",
            staged.other_client, staged.home_pane
        )),
        "the other client watching the same pane must stay untouched: {landed:?}"
    );
}

/// The stopped rows' half of the drawn model: their shared column grid, their
/// keys after the running rows, and the resume argv a row carries.
///
/// A stopped row has no tmux session id, so there is nothing the client could
/// be "viewing" among them; the pins below hold that no roster can ever hang
/// under one, even when the invoking client views a live session this menu
/// does not list.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one pinned stopped-row draw: columns, keys and resume argv"
)]
fn stopped_rows_pin_their_columns_keys_and_resume_argv() {
    let live = |name: &str, id: &str| PickerSession {
        name: name.to_owned(),
        id: id.to_owned(),
        rank: 0,
        glyph: "·".to_owned(),
        main_pane: String::new(),
        branch: String::new(),
        agents: "v1;2000;60;lead:fable5:working:%10".to_owned(),
        activity: None,
        created_at: None,
        goal: String::new(),
    };
    let stopped = [
        ae::orchestrator::PickerStopped {
            name: "parked".to_owned(),
            goal: "ship it".to_owned(),
            branch: "main".to_owned(),
            last_live: Some(900),
        },
        ae::orchestrator::PickerStopped {
            name: "older".to_owned(),
            goal: String::new(),
            branch: String::new(),
            last_live: None,
        },
    ];
    let launcher = vec!["/opt/ae".to_owned()];
    let resume = ae::orchestrator::PickerResume {
        client: "/dev/ttys001",
        client_pid: "42",
        server_pid: "9",
        server_start: "111",
        deadline: 222,
        launcher: &launcher,
    };
    let sessions = [live("hub", "$1")];
    let menu = ae::orchestrator::menu_for_client_session_in(
        &sessions,
        &stopped,
        &[],
        true,
        &ae::theme::Palette::DARCULA,
        Some("/dev/ttys001"),
        Some("$1"),
        Some(&resume),
        ae::orchestrator::PickerBounds {
            height: 12,
            width: 100,
            now_epoch: 2_000,
        },
        &ae::theme::FleetOrder::EMPTY,
    )
    .expect("room for one running and two stopped rows");
    assert_eq!(
        menu.items
            .iter()
            .map(|item| item.key.as_str())
            .collect::<Vec<_>>(),
        ["1", "", "2", "3"],
        "the current session's agent row stays keyless; stopped rows continue after it"
    );
    assert_eq!(
        menu.title,
        " ae session — 1 running · 2 stopped · 0 need you — prefix a "
    );
    // The name column is the widest DRAWN name, shared by both kinds of row.
    assert!(
        menu.items[0].label.starts_with("hub   "),
        "{}",
        menu.items[0].label
    );
    assert!(
        menu.items[1].label.contains("lead"),
        "{}",
        menu.items[1].label
    );
    assert!(
        menu.items[2].label.starts_with("parked "),
        "{}",
        menu.items[2].label
    );
    assert!(
        menu.items[2].label.contains("stopped"),
        "{}",
        menu.items[2].label
    );
    assert!(menu.items[2].label.contains("✖"), "{}", menu.items[2].label);
    assert!(
        menu.items[2].label.contains("main"),
        "{}",
        menu.items[2].label
    );
    let argv = display_menu_for_client_args(&ServerId::Ambient, Some("/dev/ttys001"), &menu, false);
    let resumed = argv
        .iter()
        .find(|word| word.contains("'--picker-resume'"))
        .unwrap_or_else(|| panic!("the stopped row's command is in the argv: {argv:?}"));
    for exact in [
        "'/opt/ae' 'orchestrator' '--picker-resume' 'parked'",
        "'--client' '/dev/ttys001'",
        "'--client-pid' '42'",
        "'--server-pid' '9'",
        "'--server-start' '111'",
        "'--deadline' '222'",
    ] {
        assert!(resumed.contains(exact), "{exact} missing from {resumed}");
    }
    assert!(
        !argv.iter().any(|word| word.contains("agents, ")),
        "no stopped row carries a roster summary: {argv:?}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one durable stopped row drawn, chosen and resumed against a real server"
)]
fn a_stopped_row_resumes_its_session_for_the_clicking_client_and_leaves_no_view_mode() {
    let scratch = scratch("stopped-resume");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the stopped-row action cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_picker_config(&project, &config);
    let staged = stage(&socket, &main);
    // A durable ae session on THIS server with no tmux session behind it: the
    // exact shape a stopped row is built from.
    launch_ae_session(&socket, &scratch, &root, &project, &config, "parked");
    assert!(
        tmux(&socket, &main, &["kill-session", "-t", "=parked"]).0,
        "park the session: state stays, tmux does not"
    );
    assert!(!tmux(&socket, &main, &["has-session", "-t", "=parked"]).0);

    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "the stopped-row menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |text| text.contains("ae session —") && text.contains("parked"),
            );
            assert!(
                seen.contains("stopped"),
                "the row is marked stopped: {seen}"
            );
            assert!(seen.contains("0 running · 1 stopped"), "{seen}");
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "1"]).0);
            seen
        });
        let output = picker_invocation(
            &socket,
            &scratch,
            &root,
            &config,
            &staged.ids[0],
            &staged.client,
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "popup: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        driver.join().expect("the stopped-row key driver")
    });
    assert!(drawn.contains("parked"), "{drawn}");

    // The row's one job: start the session, then hand THIS client to it.
    wait_for(
        "the stopped row's resume",
        || {
            let exists = tmux(&socket, &main, &["has-session", "-t", "=parked"]).0;
            let clients = tmux(
                &socket,
                &main,
                &["list-clients", "-F", "#{client_name}|#{client_session}"],
            )
            .1;
            format!("{exists}|{clients}")
        },
        |seen| {
            let (exists, clients) = seen.split_once('|').unwrap_or(("false", ""));
            exists == "true"
                && clients
                    .lines()
                    .any(|line| line.starts_with(&format!("{}|parked", staged.client)))
        },
    );
    let clients = tmux(
        &socket,
        &main,
        &["list-clients", "-F", "#{client_name}|#{client_session}"],
    )
    .1;
    assert!(
        clients.contains(&format!("{}|home", staged.other_client)),
        "the other client must not move: {clients}"
    );

    // The continuation captures the launcher's stdout and stderr, and
    // tmux paints a background `run-shell` job's output into VIEW MODE over
    // the best session's active pane — after a resume that IS the resumed
    // session, so the human met `Resuming session …` and the attach hint,
    // neither of which describes a route that hands the captured client over
    // itself. The route is SILENT on success: settle first, because the job's
    // output is delivered asynchronously and a stray print must get every
    // chance to appear, then read the mode of the pane the client now views.
    let mut mode = String::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        mode = tmux(
            &socket,
            &main,
            &[
                "display-message",
                "-p",
                "-c",
                &staged.client,
                "#{pane_in_mode}",
            ],
        )
        .1
        .trim()
        .to_owned();
        if mode != "0" {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(mode, "0", "a picker resume must leave no pane in view mode");
    let seen = tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1;
    assert!(
        !seen.contains("Attach with:") && !seen.contains("Resuming session"),
        "a picker resume must print neither launcher line into the client's view: {seen}"
    );
}

#[derive(Clone, Copy)]
enum StaleLead {
    Moved,
    Vanished,
}

/// Open a row while its build-time-proven lead becomes stale. The row must
/// still switch to the captured session id, but must never follow that stale
/// pane into another session.
#[allow(
    clippy::too_many_lines,
    reason = "one open-mutate-choose race with all observable postconditions"
)]
fn stale_lead_row_lands_in_session(tag: &str, stale: StaleLead, focus_hook: bool) {
    let scratch = scratch(tag);
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the guarded picker row cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let staged = stage(&socket, &main);
    let argv = picker_argv(&socket, &staged, None);

    let foreign_view = if matches!(stale, StaleLead::Moved) {
        assert!(
            tmux(
                &socket,
                &main,
                &["new-session", "-d", "-s", "foreign", "-x", "80", "-y", "24"]
            )
            .0
        );
        assert!(
            tmux(&socket, &main, &["new-window", "-d", "-t", "foreign"]).0,
            "a second foreign window"
        );
        Some(
            tmux(
                &socket,
                &main,
                &[
                    "display-message",
                    "-p",
                    "-t",
                    "foreign",
                    "#{window_id}|#{pane_id}",
                ],
            )
            .1
            .trim()
            .to_owned(),
        )
    } else {
        None
    };

    if focus_hook {
        let hook = format!(
            "if-shell -F -t {} \"#{{==:#{{session_id}},{}}}\" \
             \"select-window -t {} ; select-pane -t {}\"",
            staged.ids[0], staged.hub_id, staged.ids[0], staged.ids[0]
        );
        assert!(
            tmux(
                &socket,
                &main,
                &[
                    "set-hook",
                    "-t",
                    &staged.ids[0],
                    "client-session-changed",
                    &hook,
                ],
            )
            .0,
            "install the production focus hook"
        );
    }

    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            wait_for(
                "the stale-lead menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                picker_is_open,
            );
            match stale {
                StaleLead::Moved => {
                    assert!(
                        tmux(
                            &socket,
                            &watcher,
                            &["join-pane", "-d", "-s", &staged.ids[0], "-t", "foreign:1"]
                        )
                        .0,
                        "move the captured lead after the menu opened"
                    );
                    if focus_hook {
                        let after_join = tmux(
                            &socket,
                            &watcher,
                            &[
                                "display-message",
                                "-p",
                                "-t",
                                "foreign",
                                "#{window_id}|#{pane_id}",
                            ],
                        )
                        .1;
                        assert_eq!(
                            after_join.trim(),
                            foreign_view.as_deref().unwrap_or_default(),
                            "join-pane -d changed the foreign view before the choice"
                        );
                    }
                }
                StaleLead::Vanished => assert!(
                    tmux(&socket, &watcher, &["kill-pane", "-t", &staged.ids[0]]).0,
                    "kill the captured lead after the menu opened"
                ),
            }
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "1"]).0);
        });
        // A vanished `-t` may make tmux report the guarded tail as failed; the
        // externally visible contract is that the preceding session switch won.
        let _ = run_tmux(&argv, &main);
        driver
            .join()
            .unwrap_or_else(|_| panic!("the stale-lead key driver"));
    });

    let landed = wait_for(
        "the stale-lead session switch",
        || {
            tmux(
                &socket,
                &main,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| {
            seen.lines()
                .any(|line| line.starts_with(&format!("{}|hub|", staged.client)))
        },
    );
    assert!(
        landed.contains(&format!(
            "{}|home|{}",
            staged.other_client, staged.home_pane
        )),
        "the other client moved: {landed}"
    );
    if let Some(before) = foreign_view {
        let after = tmux(
            &socket,
            &main,
            &[
                "display-message",
                "-p",
                "-t",
                "foreign",
                "#{window_id}|#{pane_id}",
            ],
        )
        .1;
        assert_eq!(
            after.trim(),
            before,
            "the stale pane must not select its new session's window"
        );
    }
}

#[test]
fn a_main_pane_moved_after_open_cannot_pull_the_client_into_its_new_session() {
    stale_lead_row_lands_in_session("moved-lead", StaleLead::Moved, false);
}

#[test]
fn the_focus_hook_cannot_change_a_foreign_view_after_its_lead_moved() {
    stale_lead_row_lands_in_session("moved-lead-hook", StaleLead::Moved, true);
}

#[test]
fn a_main_pane_killed_after_open_still_leaves_the_client_in_the_session() {
    stale_lead_row_lands_in_session("vanished-lead", StaleLead::Vanished, false);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one client-marker fixture also proves picker placement and pane stability"
)]
fn popup_marks_the_clients_session_not_the_calling_panes_session() {
    let scratch = scratch("open-marker-client-session");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the picker marker cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_picker_config(&project, &config);
    for session in ["clicked", "viewed"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    assert!(
        tmux(
            &socket,
            &scratch,
            &["split-window", "-d", "-h", "-t", "viewed"]
        )
        .0
    );
    let client = nested_client(&socket, &scratch, "viewed", "viewer");
    let viewed_right_pane = select_client_right_pane(&socket, &scratch, "viewed", &client);
    let clicked_pane = try_first_pane(
        |args| tmux(&socket, &scratch, args),
        &["-t", "clicked"],
        Instant::now() + SETUP_WAIT,
    )
    .unwrap_or_else(|why| panic!("clicked session has a pane: {why}"));

    let option = |session: &str| picker_marker(&socket, &scratch, session);
    let open_and_choose = |key: &str| {
        std::thread::scope(|scope| {
            let driver = scope.spawn(|| {
                let menu = wait_for(
                    "the marked picker",
                    || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", "viewer"]).1,
                    picker_is_open,
                );
                let marks = (option("viewed"), option("clicked"));
                let active_pane = tmux(
                    &socket,
                    &scratch,
                    &["display-message", "-p", "-c", &client, "#{pane_id}"],
                )
                .1
                .trim()
                .to_owned();
                assert!(tmux(&socket, &scratch, &["send-keys", "-t", "viewer", key]).0);
                (marks, active_pane, menu)
            });
            let output = ae()
                .env("HOME", &scratch)
                .env("AE_HOME", &root)
                .env("CONFIG_FILE", &config)
                .env("TMUX_TMPDIR", &scratch)
                .env("TMUX", format!("{},0,0", socket.display()))
                .env("TMUX_PANE", &clicked_pane)
                .args(["orchestrator", "--popup", "--client", &client])
                .output()
                .expect("the picker invocation runs");
            assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
            driver.join().expect("the marker reader")
        })
    };

    let ((viewed_mark, clicked_mark), active_pane, menu) = open_and_choose("q");
    let title_left = menu
        .lines()
        .find(|line| picker_is_open(line))
        .and_then(|line| {
            line.chars()
                .position(|character| matches!(character, '╭' | '┌'))
        });
    assert_eq!(
        title_left,
        Some(0),
        "picker must touch client left edge:\n{menu}"
    );
    assert_eq!(
        active_pane, viewed_right_pane,
        "opening the picker must not move the client off its active right pane"
    );
    assert!(
        viewed_mark.parse::<i64>().is_ok(),
        "the client's session owns the epoch marker: {viewed_mark:?}"
    );
    assert!(
        clicked_mark.is_empty(),
        "the calling pane's different session stays unmarked: {clicked_mark:?}"
    );
    assert_eq!(
        option("viewed"),
        viewed_mark,
        "Escape has no close hook, so the mark remains until another clear path"
    );

    let first_epoch = viewed_mark.parse::<i64>().unwrap_or_default();
    std::thread::sleep(Duration::from_secs(1));
    let ((reopened_mark, _), _, _) = open_and_choose("q");
    let reopened_epoch = reopened_mark.parse::<i64>().unwrap_or_default();
    assert!(
        reopened_epoch > first_epoch && option("viewed") == reopened_mark,
        "reopening refreshes the epoch and keeps the open menu lit: {reopened_mark:?}"
    );

    let ((selected_mark, _), _, _) = open_and_choose("1");
    assert!(selected_mark.parse::<i64>().is_ok(), "{selected_mark:?}");
    assert!(
        option("viewed").is_empty(),
        "choosing a row clears the originating session's marker"
    );
}

fn write_picker_config(project: &Path, config: &Path) {
    assert!(fs::create_dir_all(project).is_ok());
    assert!(
        fs::write(
            config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
}

fn write_watchdog_picker_config(project: &Path, config: &Path, scratch: &Path) {
    write_watchdog_picker_config_with(project, config, scratch, "");
}

fn write_watchdog_picker_config_with(
    project: &Path,
    config: &Path,
    scratch: &Path,
    extra_workspace: &str,
) {
    use std::os::unix::fs::PermissionsExt as _;

    assert!(fs::create_dir_all(project).is_ok());
    let codex = scratch.join("codex");
    assert!(
        fs::write(&codex, "#!/bin/sh\nexec sleep 600\n").is_ok(),
        "a long-lived fake codex"
    );
    assert!(
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).is_ok(),
        "an executable fake codex"
    );
    crate::warm::script(&codex);
    assert!(
        fs::write(
            config,
            format!(
                "[profiles]\nidle = \"{}\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n{extra_workspace}",
                codex.display()
            ),
        )
        .is_ok()
    );
}

fn picker_marker(socket: &Path, scratch: &Path, session: &str) -> String {
    menu_marker(socket, scratch, session, ae::theme::MENU_OPEN_OPTION)
}

fn settings_marker(socket: &Path, scratch: &Path, session: &str) -> String {
    menu_marker(socket, scratch, session, ae::theme::SETTINGS_OPEN_OPTION)
}

fn menu_marker(socket: &Path, scratch: &Path, session: &str, option: &str) -> String {
    tmux(
        socket,
        scratch,
        &["show-options", "-qv", "-t", session, option],
    )
    .1
    .trim()
    .to_owned()
}

/// Put `client` on `session`'s right pane and prove it is the live view.
fn select_client_right_pane(socket: &Path, scratch: &Path, session: &str, client: &str) -> String {
    let listing = tmux(
        socket,
        scratch,
        &[
            "list-panes",
            "-t",
            session,
            "-F",
            "#{pane_id}|#{pane_at_right}",
        ],
    )
    .1;
    let right = listing
        .lines()
        .find_map(|line| line.strip_suffix("|1"))
        .unwrap_or_else(|| panic!("{session} right pane: {listing}"));
    assert!(
        tmux(socket, scratch, &["select-pane", "-t", right]).0,
        "the picker opens while the right pane is active"
    );
    assert_eq!(
        tmux(
            socket,
            scratch,
            &["display-message", "-p", "-c", client, "#{pane_id}"],
        )
        .1
        .trim(),
        right,
        "the nested client must start on the right pane"
    );
    right.to_owned()
}

fn launch_ae_session(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    project: &Path,
    config: &Path,
    session: &str,
) {
    let dir = root.join("sessions").join(session);
    let first_start = !state_kept(&dir);
    let output = ae()
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("HOME", scratch)
        .env("TMUX_TMPDIR", scratch)
        .arg(ae::cli::LAUNCH)
        .args([
            "--home",
            &root.display().to_string(),
            "--cwd",
            &project.display().to_string(),
            "--global",
            &config.display().to_string(),
            "--server-kind",
            "socket",
            "--server",
            &socket.display().to_string(),
            "--no-attach",
            "--",
            "--local",
            session,
        ])
        .output()
        .unwrap_or_else(|why| panic!("launch {session}: {why}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "launch {session}: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // An idle seat's launch returned before its pane recorded the seat, and a
    // fixture plants its own rows next. A repeat launch's old rows prove nothing.
    if first_start {
        seat_recorded(|file| scratch_text(&dir, file), Instant::now() + PANE_WAIT);
    }
}

fn write_settings_config(project: &Path, config: &Path) {
    assert!(fs::create_dir_all(project).is_ok());
    assert!(
        fs::write(
            config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\norchestrator = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
}

fn write_settings_quota_overlay(project: &Path, clients: &str) {
    let dir = project.join(".ae");
    assert!(fs::create_dir_all(&dir).is_ok(), "local config directory");
    assert!(
        fs::write(dir.join("config"), clients).is_ok(),
        "local quota config"
    );
}

fn write_settings_claude_quota(home: &Path, used: u8, observed_at: i64) {
    assert!(fs::create_dir_all(home).is_ok(), "Claude config home");
    let reset = ae::time::Timestamp::from_epoch(observed_at + 7_200);
    let cache = format!(
        "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{},\"utilization\":{{\"limits\":[{{\"kind\":\"session\",\"group\":\"session\",\"percent\":{used},\"resets_at\":\"{reset}\",\"scope\":null}}]}}}}}}\n",
        observed_at * 1_000,
    );
    assert!(fs::write(home.join(".claude.json"), cache).is_ok());
}

#[allow(
    clippy::too_many_arguments,
    reason = "one exact settings invocation tuple"
)]
fn settings_invocation(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    caller_pane: &str,
    client: &str,
    action: Option<(&str, &str, &str, &str, &str, &str, i64)>,
) -> std::process::Output {
    settings_invocation_command(socket, scratch, root, config, caller_pane, client, action)
        .output()
        .unwrap_or_else(|error| panic!("the settings invocation runs: {error}"))
}

#[allow(
    clippy::too_many_arguments,
    reason = "one exact settings invocation tuple"
)]
fn settings_invocation_command(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    caller_pane: &str,
    client: &str,
    action: Option<(&str, &str, &str, &str, &str, &str, i64)>,
) -> super::cli::Runner {
    let mut command = ae();
    command
        .env("HOME", scratch)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", socket)
        .env("TMUX_TMPDIR", scratch)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", caller_pane)
        .arg("orchestrator");
    if let Some((target, uuid, client_pid, server_pid, server_start, verb, deadline)) = action {
        command.args([
            "--settings-apply",
            verb,
            "--target",
            target,
            "--uuid",
            uuid,
            "--client",
            client,
            "--client-pid",
            client_pid,
            "--server-pid",
            server_pid,
            "--server-start",
            server_start,
            "--deadline",
            &deadline.to_string(),
        ]);
    } else {
        command.args(["--settings", "--client", client]);
    }
    command
}

#[allow(
    clippy::too_many_arguments,
    reason = "one direct terminal tuple proves independent client geometry"
)]
fn direct_terminal_client(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    session: &str,
    width: usize,
    height: usize,
    record: &Path,
) -> (String, OwnedChild) {
    let command = format!(
        "stty cols {width} rows {height}; exec tmux -u -S {} attach-session -t ={session}",
        socket.display()
    );
    // The clients attached BEFORE this one, so the client this call adds is
    // proven by exclusion. A bare suffix match would accept an earlier client
    // with the same session and geometry, and a second direct client on the
    // session would then be "proven" before it had attached at all.
    let before: Vec<String> = tmux(socket, scratch, &["list-clients", "-F", "#{client_name}"])
        .1
        .lines()
        .map(ToOwned::to_owned)
        .collect();
    let mut terminal = helper_by_name("script");
    // `script` writes its typescript through stdio, fully buffered: BSD flushes
    // a full 4096-byte block or its 30-second timer (`-t time`), util-linux the
    // same until `--flush`. Every geometry wait reads the record well inside
    // PATIENCE, so the recorder flushes each write — otherwise a client that
    // received under 4096 bytes reads as a client that received nothing.
    if cfg!(target_os = "macos") {
        terminal.args([
            "-F".to_owned(),
            "-q".to_owned(),
            record.display().to_string(),
            "sh".to_owned(),
            "-c".to_owned(),
            command,
        ]);
    } else {
        terminal.args([
            "--flush".to_owned(),
            "-q".to_owned(),
            "-c".to_owned(),
            command,
            record.display().to_string(),
        ]);
    }
    terminal
        .env("HOME", scratch)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("TMUX_TMPDIR", scratch)
        .env("TERM", "xterm-256color")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = terminal
        .spawn()
        .unwrap_or_else(|error| panic!("private direct terminal starts: {error}"));
    let suffix = format!("|{session}|{width}x{height}");
    let client = wait_for(
        "private direct menu client",
        || {
            tmux(
                socket,
                scratch,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| {
            seen.lines()
                .any(|line| newly_attached(line, &suffix, &before).is_some())
        },
    );
    let client = client
        .lines()
        .find_map(|line| newly_attached(line, &suffix, &before).map(ToOwned::to_owned))
        .unwrap_or_else(|| panic!("private direct menu client: {client}"));
    (client, child)
}

/// The client name on one `list-clients` line that carries `suffix` (session
/// and geometry) and was NOT among the clients attached `before` — the one a
/// `direct_terminal_client` call just added, by exclusion.
fn newly_attached<'a>(line: &'a str, suffix: &str, before: &[String]) -> Option<&'a str> {
    line.strip_suffix(suffix)
        .filter(|name| !before.iter().any(|seen| seen == name))
}

fn select_direct_client_pane(
    socket: &Path,
    scratch: &Path,
    session: &str,
    client: &str,
    right: bool,
) -> String {
    let side = if right { "right" } else { "left" };
    let listing = tmux(
        socket,
        scratch,
        &[
            "list-panes",
            "-t",
            session,
            "-F",
            "#{pane_id}|#{pane_at_left}|#{pane_at_right}",
        ],
    )
    .1;
    let pane = listing
        .lines()
        .find_map(|line| {
            let fields: Vec<_> = line.split('|').collect();
            let at_side = if right {
                fields.get(2) == Some(&"1")
            } else {
                fields.get(1) == Some(&"1")
            };
            at_side.then(|| fields.first().copied())?
        })
        .unwrap_or_else(|| panic!("{session} {side} pane: {listing}"));
    assert!(
        tmux(socket, scratch, &["select-pane", "-t", pane]).0,
        "the direct client selects its {side} pane"
    );
    for (target, context) in [
        (
            vec!["display-message", "-p", "-c", client, "#{pane_id}"],
            "direct client",
        ),
        (
            vec!["display-message", "-p", "-t", session, "#{pane_id}"],
            "settings target",
        ),
    ] {
        assert_eq!(
            tmux(socket, scratch, &target).1.trim(),
            pane,
            "the {context} resolves {side} pane"
        );
    }
    pane.to_owned()
}

#[allow(
    clippy::disallowed_methods,
    reason = "the direct terminal record must be repeatedly read before its client detaches"
)]
fn wait_for_direct_settings_geometry(record: &Path, expected: &str) -> (MenuGeometry, Vec<u8>) {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        last = fs::read(record).unwrap_or_default();
        if let Some(geometry) = direct_settings_geometry(&last)
            && String::from_utf8_lossy(&last).contains(expected)
        {
            return (geometry, last);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let tail_start = last.len().saturating_sub(600);
    let tail = String::from_utf8_lossy(&last[tail_start..]);
    panic!("direct settings terminal title never settled; terminal tail={tail:?}");
}

#[allow(
    clippy::too_many_arguments,
    reason = "one direct settings draw tuple proves independent client geometry"
)]
fn draw_direct_settings_menu(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    width: usize,
    right: bool,
    label: &str,
    expected: &str,
) -> DirectMenu {
    let record = scratch.join(format!("settings-{label}-{width}-{right}.terminal"));
    let (client, terminal) =
        direct_terminal_client(socket, scratch, root, config, "viewed", width, 40, &record);
    let caller_pane = select_direct_client_pane(socket, scratch, "viewed", &client, right);
    let mut settings =
        settings_invocation_command(socket, scratch, root, config, &caller_pane, &client, None);
    let settings = settings
        .spawn()
        .unwrap_or_else(|error| panic!("the direct settings invocation starts: {error}"));
    let (geometry, raw) = wait_for_direct_settings_geometry(&record, expected);
    assert!(
        tmux(socket, scratch, &["detach-client", "-t", &client]).0,
        "the direct client detaches after its terminal capture"
    );
    let output = settings
        .wait_with_output()
        .unwrap_or_else(|error| panic!("the direct settings invocation reaps: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "direct settings: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let terminal = terminal
        .wait_with_output()
        .unwrap_or_else(|error| panic!("the direct terminal reaps: {error}"));
    assert_eq!(
        terminal.status.code(),
        Some(0),
        "direct terminal: {terminal:?}"
    );
    assert!(!raw.is_empty(), "direct terminal record has bytes");
    DirectMenu { geometry, raw }
}

fn assert_direct_menu_geometry(geometry: MenuGeometry, width: usize, columns: usize) {
    assert_eq!(
        geometry,
        MenuGeometry {
            left: width - columns,
            right: width - 1,
        },
        "direct menu occupies its final budget at the invoking client edge"
    );
}

/// A centred dialog is symmetric on its client: its middle column is the
/// client's middle column, whatever its width.
fn assert_direct_dialog_centred(geometry: MenuGeometry, width: usize) {
    let columns = geometry.right.saturating_sub(geometry.left) + 1;
    let middle = geometry.left + columns / 2;
    assert!(
        middle.abs_diff(width / 2) <= 1,
        "dialog centred on a {width}-column client: {geometry:?}"
    );
}

#[allow(
    clippy::disallowed_methods,
    reason = "the direct terminal record must be repeatedly read before its client detaches"
)]
fn wait_for_direct_dialog_geometry(record: &Path, expected: &str) -> (MenuGeometry, Vec<u8>) {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        last = fs::read(record).unwrap_or_default();
        if let Some(geometry) = direct_dialog_geometry(&last)
            && String::from_utf8_lossy(&last).contains(expected)
        {
            return (geometry, last);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let tail_start = last.len().saturating_sub(600);
    let tail = String::from_utf8_lossy(&last[tail_start..]);
    panic!("direct quota dialog title never settled; terminal tail={tail:?}");
}

/// The quota-dialog tail with the pid pair a settings entry captured.
fn quota_dialog_tail(
    client: &str,
    client_pid: &str,
    server_pid: &str,
    server_start: &str,
    session_id: &str,
) -> Vec<String> {
    [
        "--quota-dialog",
        "--client",
        client,
        "--client-pid",
        client_pid,
        "--server-pid",
        server_pid,
        "--server-start",
        server_start,
        "--session-id",
        session_id,
    ]
    .map(ToOwned::to_owned)
    .to_vec()
}

/// The live identity behind one client on its server.
///
/// The session comes from `list-clients`, the same source the product reads:
/// `display-message -c` does not scope `#{session_id}` to the client and would
/// name whatever session that format happens to resolve to instead.
fn dialog_identity(socket: &Path, scratch: &Path, session: &str, client: &str) -> Vec<String> {
    let listed = tmux(
        socket,
        scratch,
        &[
            "list-clients",
            "-F",
            "#{client_name}|#{client_pid}|#{session_id}",
        ],
    )
    .1;
    let (client_pid, session_id) = listed
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{client}|")))
        .and_then(|rest| rest.split_once('|'))
        .unwrap_or_else(|| panic!("the client answers pid and session: {listed:?}"));
    assert!(!client_pid.is_empty(), "the client answers its pid");
    assert!(
        session_id.starts_with('$'),
        "the client answers its session: {session_id:?}"
    );
    let server = tmux(
        socket,
        scratch,
        &[
            "display-message",
            "-p",
            "-t",
            session,
            "#{pid}|#{start_time}",
        ],
    )
    .1
    .trim()
    .to_owned();
    let (server_pid, server_start) = server
        .split_once('|')
        .unwrap_or_else(|| panic!("the server answers pid and start: {server:?}"));
    quota_dialog_tail(client, client_pid, server_pid, server_start, session_id)
}

fn quota_dialog_invocation_command(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    caller_pane: &str,
    tail: &[String],
) -> super::cli::Runner {
    let mut command = ae();
    command
        .env("HOME", scratch)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", socket)
        .env("TMUX_TMPDIR", scratch)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", caller_pane)
        .arg("orchestrator")
        .args(tail);
    command
}

#[allow(
    clippy::too_many_arguments,
    reason = "one direct dialog draw tuple proves centred client geometry"
)]
fn draw_direct_quota_dialog(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    width: usize,
    right: bool,
    label: &str,
) -> DirectMenu {
    let record = scratch.join(format!("quota-dialog-{label}-{width}-{right}.terminal"));
    let (client, terminal) =
        direct_terminal_client(socket, scratch, root, config, "viewed", width, 40, &record);
    let caller_pane = select_direct_client_pane(socket, scratch, "viewed", &client, right);
    let tail = dialog_identity(socket, scratch, "viewed", &client);
    let mut dialog =
        quota_dialog_invocation_command(socket, scratch, root, config, &caller_pane, &tail);
    let dialog = dialog
        .spawn()
        .unwrap_or_else(|error| panic!("the direct quota dialog invocation starts: {error}"));
    let (geometry, raw) = wait_for_direct_dialog_geometry(&record, "Session 5h");
    assert!(
        tmux(socket, scratch, &["detach-client", "-t", &client]).0,
        "the direct client detaches after its terminal capture"
    );
    let output = dialog
        .wait_with_output()
        .unwrap_or_else(|error| panic!("the direct quota dialog invocation reaps: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "direct quota dialog: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let terminal = terminal
        .wait_with_output()
        .unwrap_or_else(|error| panic!("the direct terminal reaps: {error}"));
    assert_eq!(
        terminal.status.code(),
        Some(0),
        "direct terminal: {terminal:?}"
    );
    assert!(!raw.is_empty(), "direct terminal record has bytes");
    DirectMenu { geometry, raw }
}

fn picker_invocation(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    caller_pane: &str,
    client: &str,
) -> std::process::Output {
    ae().env("HOME", scratch)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", socket)
        .env("TMUX_TMPDIR", scratch)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", caller_pane)
        .args(["orchestrator", "--popup", "--client", client])
        .output()
        .unwrap_or_else(|error| panic!("the picker invocation runs: {error}"))
}

#[allow(clippy::too_many_arguments, reason = "one real menu draw tuple")]
fn choose_settings_row(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    caller_pane: &str,
    client: &str,
    viewer: &str,
    other_viewer: &str,
    expected: &str,
    key: &str,
) -> String {
    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let menu = wait_for(
                "settings menu",
                || tmux(socket, scratch, &["capture-pane", "-p", "-t", viewer]).1,
                |seen| seen.contains("settings") && seen.contains(expected),
            );
            let other = tmux(socket, scratch, &["capture-pane", "-p", "-t", other_viewer]).1;
            assert!(!other.contains(expected), "menu leaked: {other}");
            assert!(tmux(socket, scratch, &["send-keys", "-t", viewer, key]).0);
            menu
        });
        let output = settings_invocation(socket, scratch, root, config, caller_pane, client, None);
        assert_eq!(
            output.status.code(),
            Some(0),
            "settings: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        driver
            .join()
            .unwrap_or_else(|_| panic!("settings key driver panicked"))
    })
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one private-tmux Start, renamed Resume and stale-target lifecycle story"
)]
fn settings_starts_then_resumes_the_exact_renamed_role_without_switching_its_client() {
    let scratch = scratch("orchestrator-actions");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so settings actions cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "viewed",
                ae::theme::VERSION_OPTION,
                "ae 2099.1.2",
            ],
        )
        .0
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["split-window", "-d", "-h", "-t", "viewed"]
        )
        .0
    );
    let clicked = nested_client(&socket, &scratch, "viewed", "settings-viewer");
    let untouched = nested_client(&socket, &scratch, "viewed", "settings-other");
    let caller_pane = select_client_right_pane(&socket, &scratch, "viewed", &clicked);

    let start_menu = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "settings-viewer",
        "settings-other",
        "Start orchestrator",
        "s",
    );
    assert!(start_menu.contains("ae 2099.1.2 settings"), "{start_menu}");
    let role_dir = root.join("sessions/orchestrator");
    wait_for(
        "canonical role Start",
        || {
            let live = tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0;
            let role = ae::meta::meta_agent_role(&meta_bytes(&role_dir));
            format!("{live}|{role:?}")
        },
        |seen| seen == "true|Role",
    );
    let clients = tmux(
        &socket,
        &scratch,
        &["list-clients", "-F", "#{client_name}|#{client_session}"],
    )
    .1;
    assert!(clients.contains(&format!("{clicked}|viewed")), "{clients}");
    assert!(
        clients.contains(&format!("{untouched}|viewed")),
        "{clients}"
    );
    // The role's first start records itself now, or the Resume below would.
    seat_recorded(
        |file| scratch_text(&role_dir, file),
        Instant::now() + PANE_WAIT,
    );
    let renamed = ae()
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX_TMPDIR", &scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, "orchestrator", "renamed"])
        .output()
        .expect("rename runs");
    assert_eq!(renamed.status.code(), Some(0), "{renamed:?}");
    assert!(
        tmux(&socket, &scratch, &["kill-session", "-t", "=renamed"]).0,
        "the renamed role stops"
    );
    let renamed_dir = root.join("sessions/renamed");
    let resume_menu = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "settings-viewer",
        "settings-other",
        "Resume orchestrator 'renamed'",
        "r",
    );
    assert!(resume_menu.contains("orchestrator: stopped (renamed)"));
    wait_for(
        "exact renamed Resume",
        || {
            tmux(&socket, &scratch, &["has-session", "-t", "=renamed"])
                .0
                .to_string()
        },
        |seen| seen == "true",
    );
    wait_for(
        "renamed Resume completion",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-viewer"],
            )
            .1
        },
        |seen| seen.contains("Resumed orchestrator 'renamed'"),
    );
    assert!(tmux(&socket, &scratch, &["display-message", "-c", &clicked, ""]).0);
    let clients = tmux(
        &socket,
        &scratch,
        &["list-clients", "-F", "#{client_name}|#{client_session}"],
    )
    .1;
    assert!(clients.contains(&format!("{clicked}|viewed")), "{clients}");

    assert!(
        tmux(&socket, &scratch, &["kill-session", "-t", "=renamed"]).0,
        "the resumed role stops for the stale-row case"
    );
    let before = meta_bytes(&renamed_dir);
    assert!(!before.is_empty(), "role bytes before stale Resume");
    let parked = root.join("parked-role");
    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            wait_for(
                "stale Resume menu",
                || {
                    tmux(
                        &socket,
                        &scratch,
                        &["capture-pane", "-p", "-t", "settings-viewer"],
                    )
                    .1
                },
                |seen| seen.contains("Resume orchestrator 'renamed'"),
            );
            fs::rename(&renamed_dir, &parked).expect("remove target before Resume preflight");
            assert!(
                tmux(
                    &socket,
                    &scratch,
                    &["send-keys", "-t", "settings-viewer", "r"]
                )
                .0
            );
        });
        let output = settings_invocation(
            &socket,
            &scratch,
            &root,
            &config,
            &caller_pane,
            &clicked,
            None,
        );
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        driver.join().expect("stale Resume driver");
    });
    let refusal = wait_for(
        "stale Resume refusal",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-viewer"],
            )
            .1
        },
        |seen| seen.contains("disappeared before Resume"),
    );
    assert!(refusal.contains("Nothing was resumed"), "{refusal}");
    assert!(
        !tmux(&socket, &scratch, &["has-session", "-t", "=renamed"]).0,
        "a missing target was recreated"
    );
    fs::rename(&parked, &renamed_dir).expect("restore the exact stopped identity");
    assert_eq!(meta_bytes(&renamed_dir), before);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one expiry and two forged-identity delivery cases on one real attachment"
)]
fn settings_reports_expiry_only_to_a_reproven_attachment_and_never_to_forged_identity() {
    let scratch = scratch("settings-report-routing");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so exact-client reports cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    let clicked = nested_client(&socket, &scratch, "viewed", "report-viewer");
    let untouched = nested_client(&socket, &scratch, "viewed", "report-other");
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let identity = ae::transport::observe_server_identity(&server).expect("server identity");
    let client = ae::transport::observe_menu_client(&server, &clicked).expect("client identity");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "viewed", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let lock_path = root.join("sessions/.lifecycle.orchestrator.lock");
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the canonical lifecycle lock opens");
    held.try_lock().expect("the test holds the Start lock");
    let deadline = ae::time::Timestamp::now().epoch() + 1;
    let action_output = std::thread::scope(|scope| {
        let action = scope.spawn(|| {
            settings_invocation(
                &socket,
                &scratch,
                &root,
                &config,
                &caller_pane,
                &clicked,
                Some((
                    "orchestrator",
                    "",
                    &client.pid,
                    &identity.pid,
                    &identity.start,
                    "start",
                    deadline,
                )),
            )
        });
        std::thread::sleep(Duration::from_secs(2));
        drop(held);
        action.join().expect("expired Start action")
    });
    assert_eq!(action_output.status.code(), Some(1), "{action_output:?}");
    assert!(String::from_utf8_lossy(&action_output.stderr).contains("expired"));
    wait_for(
        "visible expiry",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "report-viewer"],
            )
            .1
        },
        |seen| seen.contains("expired"),
    );
    let other = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "report-other"],
    )
    .1;
    assert!(!other.contains("expired"), "report leaked: {other}");
    assert!(
        tmux(&socket, &scratch, &["display-message", "-c", &clicked, ""]).0,
        "clear the positive control before negative delivery checks"
    );

    for (tag, client_pid, server_pid, reason) in [
        ("client", "1", identity.pid.as_str(), "different attachment"),
        ("server", client.pid.as_str(), "1", "server was replaced"),
    ] {
        let refused = settings_invocation(
            &socket,
            &scratch,
            &root,
            &config,
            &caller_pane,
            &clicked,
            Some((
                "orchestrator",
                "",
                client_pid,
                server_pid,
                &identity.start,
                "start",
                ae::time::Timestamp::now().epoch() + 60,
            )),
        );
        assert_eq!(refused.status.code(), Some(1), "{tag}: {refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(reason),
            "{tag}: {refused:?}"
        );
        let visible = tmux(
            &socket,
            &scratch,
            &["capture-pane", "-p", "-t", "report-viewer"],
        )
        .1;
        assert!(!visible.contains(reason), "{tag} leaked: {visible}");
    }
    assert!(!state_kept(&root.join("sessions/orchestrator")));
    assert!(!tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0);
    assert!(!untouched.is_empty());
}

#[test]
#[allow(
    clippy::disallowed_methods,
    clippy::too_many_lines,
    reason = "the private fixture inspects its marker and protected scratch paths"
)]
fn settings_rechecks_role_liveness_and_uuid_after_each_captured_action() {
    const REPLACEMENT_UUID: &str = "44444444-4444-4444-8444-444444444444";
    let scratch = scratch("settings-stale-actions");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so stale settings actions cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    launch_ae_session(&socket, &scratch, &root, &project, &config, "role-source");
    let bystander_before = meta_bytes(&root.join("sessions/viewed"));
    let clicked = nested_client(&socket, &scratch, "viewed", "stale-viewer");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "viewed", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let identity = ae::transport::observe_server_identity(&server).expect("server identity");
    let client = ae::transport::observe_menu_client(&server, &clicked).expect("client identity");

    // Hold the canonical lock while a separately authorized different-name
    // role lands through the real rename path. The fixed debug marker proves
    // the continuation finished preflight before the competing role appears.
    let canonical_lock = root.join("sessions/.lifecycle.orchestrator.lock");
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&canonical_lock)
        .expect("the canonical lifecycle lock opens");
    held.try_lock().expect("the test holds the canonical lock");
    let marker = root.join(ae::session_launch::TEST_PRE_LOCK_MARKER);
    assert!(!marker.exists(), "the pre-lock marker starts absent");
    let deadline = (ae::time::Timestamp::now().epoch() + 60).to_string();
    let mut command = ae();
    command
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &socket)
        .env("TMUX_TMPDIR", &scratch)
        .env("TMUX", format!("{},fixture,0", socket.display()))
        .env("TMUX_PANE", &caller_pane)
        .args([
            "orchestrator",
            "--settings-apply",
            "start",
            "--test-pre-lock-marker",
            "--target",
            "orchestrator",
            "--uuid",
            "",
            "--client",
            &clicked,
            "--client-pid",
            &client.pid,
            "--server-pid",
            &identity.pid,
            "--server-start",
            &identity.start,
            "--deadline",
            &deadline,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("the captured Start begins");
    wait_for(
        "settings Start pre-lock marker",
        || marker.is_file().to_string(),
        |seen| seen == "true",
    );
    assert!(
        child.try_wait().expect("inspect marked Start").is_none(),
        "marked Start exited while the test still held its lifecycle lock"
    );
    assert!(!state_kept(&root.join("sessions/orchestrator")));
    assert!(!root.join("sessions/orchestrator/.launch-attempt").exists());
    assert!(!tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0);
    let source_dir = root.join("sessions/role-source");
    let mut source_meta = String::from_utf8(meta_bytes(&source_dir)).expect("text source meta");
    source_meta.push_str("meta_agent=true\n");
    let source_meta = seat_overlay(&source_meta, &root);
    assert!(fs::write(source_dir.join("meta"), source_meta).is_ok());
    let renamed = ae()
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX_TMPDIR", &scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, "role-source", "renamed-role"])
        .output()
        .expect("the competing role rename runs");
    assert_eq!(renamed.status.code(), Some(0), "{renamed:?}");
    let competing = root.join("sessions/renamed-role");
    let competing_meta = meta_bytes(&competing);
    assert_eq!(
        ae::meta::meta_agent_role(&competing_meta),
        ae::meta::MetaAgentRole::Role
    );
    drop(held);
    let stale_start = child.wait_with_output().expect("captured Start completes");
    let start_err = String::from_utf8_lossy(&stale_start.stderr);
    assert_eq!(stale_start.status.code(), Some(1), "{start_err}");
    assert!(
        start_err.contains("now recorded by 'renamed-role'"),
        "{start_err}"
    );
    assert!(!state_kept(&root.join("sessions/orchestrator")));
    assert_eq!(meta_bytes(&competing), competing_meta);
    assert_eq!(meta_bytes(&root.join("sessions/viewed")), bystander_before);
    assert!(tmux(&socket, &scratch, &["has-session", "-t", "=renamed-role"]).0);
    assert!(tmux(&socket, &scratch, &["kill-session", "-t", "=renamed-role"]).0);
    assert!(fs::remove_dir_all(&competing).is_ok());

    // Capture a stopped exact role, then make it live before invoking Resume.
    launch_ae_session(&socket, &scratch, &root, &project, &config, "renamed");
    let renamed_dir = root.join("sessions/renamed");
    let mut role_meta = String::from_utf8(meta_bytes(&renamed_dir)).expect("text role meta");
    role_meta.push_str("meta_agent=true\n");
    let role_meta = seat_overlay(&role_meta, &root);
    assert!(fs::write(renamed_dir.join("meta"), role_meta).is_ok());
    assert!(tmux(&socket, &scratch, &["kill-session", "-t", "=renamed"]).0);
    let stopped = meta_bytes(&renamed_dir);
    let uuid = ae::meta::sole_value(&stopped, "session_id")
        .map(String::from_utf8_lossy)
        .map(std::borrow::Cow::into_owned)
        .expect("saved role UUID");
    launch_ae_session(&socket, &scratch, &root, &project, &config, "renamed");
    let mut live_role = String::from_utf8(meta_bytes(&renamed_dir)).expect("text live meta");
    live_role.push_str("meta_agent=true\n");
    let live_role = seat_overlay(&live_role, &root);
    assert!(fs::write(renamed_dir.join("meta"), live_role).is_ok());
    let live_before = meta_bytes(&renamed_dir);
    let now_live = settings_invocation(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        Some((
            "renamed",
            &uuid,
            &client.pid,
            &identity.pid,
            &identity.start,
            "resume",
            ae::time::Timestamp::now().epoch() + 60,
        )),
    );
    let live_err = String::from_utf8_lossy(&now_live.stderr);
    assert_eq!(now_live.status.code(), Some(1), "{live_err}");
    assert!(
        live_err.contains("is live now; stale Resume refused"),
        "{live_err}"
    );
    assert!(tmux(&socket, &scratch, &["has-session", "-t", "=renamed"]).0);
    assert_eq!(meta_bytes(&renamed_dir), live_before);
    assert!(tmux(&socket, &scratch, &["kill-session", "-t", "=renamed"]).0);

    // Replace only the stopped identity; the captured UUID must not follow it.
    let replacement = ae::meta::rewritten(
        &String::from_utf8(meta_bytes(&renamed_dir)).expect("text stopped meta"),
        "session_id",
        Some(REPLACEMENT_UUID),
    );
    assert!(fs::write(renamed_dir.join("meta"), &replacement).is_ok());
    let replaced = settings_invocation(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        Some((
            "renamed",
            &uuid,
            &client.pid,
            &identity.pid,
            &identity.start,
            "resume",
            ae::time::Timestamp::now().epoch() + 60,
        )),
    );
    let replaced_err = String::from_utf8_lossy(&replaced.stderr);
    assert_eq!(replaced.status.code(), Some(1), "{replaced_err}");
    assert!(replaced_err.contains("was replaced"), "{replaced_err}");
    assert!(!tmux(&socket, &scratch, &["has-session", "-t", "=renamed"]).0);
    assert_eq!(meta_bytes(&renamed_dir), replacement.as_bytes());
    assert_eq!(meta_bytes(&root.join("sessions/viewed")), bystander_before);
}

/// `meta` as the seat records it: the role claim with state root `root`'s seat
/// overlay as its one local config, which the role census requires. The
/// overlay is written empty, so a later resume reads it as any overlay.
fn seat_overlay(meta: &str, root: &Path) -> String {
    let overlay = root.join("orchestrator.config");
    assert!(fs::write(&overlay, "").is_ok(), "the empty seat overlay");
    ae::meta::rewritten(meta, "local_config", Some(&overlay.display().to_string()))
}

fn rendered_status(socket: &Path, scratch: &Path, client: &str) -> String {
    tmux(
        socket,
        scratch,
        &[
            "display-message",
            "-p",
            "-c",
            client,
            "#{E:status-format[1]}",
        ],
    )
    .1
}

fn measured_cursor_width(
    socket: &Path,
    scratch: &Path,
    session: &str,
    print_command: &str,
) -> String {
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "new-session",
                "-d",
                "-s",
                session,
                "-x",
                "80",
                "-y",
                "5",
                print_command,
            ],
        )
        .0,
        "create the width-measurement pane for {session}"
    );
    let width = wait_for(
        session,
        || {
            tmux(
                socket,
                scratch,
                &["list-panes", "-t", session, "-F", "#{cursor_x}"],
            )
            .1
        },
        |seen| seen.trim() != "0" && !seen.trim().is_empty(),
    );
    assert!(
        tmux(socket, scratch, &["kill-session", "-t", session]).0,
        "remove the width-measurement pane for {session}"
    );
    width.trim().to_owned()
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one private-tmux quota provenance and three-boundary settings story"
)]
fn settings_quota_uses_the_invoking_overlay_and_degrades_without_losing_the_action() {
    let scratch = scratch("settings-quota");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so settings quota cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let viewed_project = scratch.join("viewed-project");
    let other_project = scratch.join("other-project");
    let config = scratch.join("config");
    write_settings_config(&viewed_project, &config);
    assert!(fs::create_dir_all(&other_project).is_ok());
    write_settings_quota_overlay(
        &viewed_project,
        concat!(
            "[clients]\n",
            "menu-claude = claude config_home=$HOME/.menu-claude\n",
            "menu-grok = grok\n",
            "[profiles]\n",
            "menu-supported = menu-claude\n",
            "menu-unsupported = menu-grok\n",
        ),
    );
    write_settings_quota_overlay(
        &other_project,
        "[clients]\nleak-client = agy\n[profiles]\nleak-profile = leak-client\n",
    );
    let now = ae::time::Timestamp::now().epoch();
    write_settings_claude_quota(&scratch.join(".menu-claude"), 82, now);

    launch_ae_session(&socket, &scratch, &root, &viewed_project, &config, "viewed");
    launch_ae_session(&socket, &scratch, &root, &other_project, &config, "other");
    let clicked = nested_client(&socket, &scratch, "viewed", "quota-viewer");
    let untouched = nested_client(&socket, &scratch, "viewed", "quota-other");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &clicked, "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "quota-viewer",
                "-x",
                "90",
                "-y",
                "40"
            ]
        )
        .0
    );
    wait_for(
        "medium settings quota client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &clicked,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "90x40",
    );
    let full = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "quota-viewer",
        "quota-other",
        "Client quotas...",
        "Escape",
    );
    assert!(!full.contains("quota  claude/menu-claude"), "{full}");
    assert!(!full.contains("quota  grok/menu-grok"), "{full}");
    assert!(!full.contains('+'), "{full}");
    assert!(!full.contains("leak-client"), "{full}");
    assert!(full.contains("Start orchestrator"), "{full}");
    assert!(
        !tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0,
        "Escape on the quota entry never acted"
    );
    let selected_style = format!(
        "#[bg={} fg={}]",
        ae::theme::Palette::DARCULA.selected,
        ae::theme::Palette::DARCULA.selected_ink,
    );
    let settings_selected = format!("#[range=user|ae-settings]{selected_style} ⚙ #[norange]");
    let picker_selected = format!("#[range=user|ae]{selected_style}");
    let after_escape = rendered_status(&socket, &scratch, &clicked);
    assert!(
        settings_marker(&socket, &scratch, "viewed")
            .parse::<i64>()
            .is_ok(),
        "Escape leaves only bounded transient settings state"
    );
    assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
    assert!(after_escape.contains(&settings_selected), "{after_escape}");
    assert!(!after_escape.contains(&picker_selected), "{after_escape}");

    let (picker, settings_during_picker, picker_during_picker, picker_status) =
        std::thread::scope(|scope| {
            let driver = scope.spawn(|| {
                let picker = wait_for(
                    "picker replacing an escaped settings menu",
                    || {
                        tmux(
                            &socket,
                            &scratch,
                            &["capture-pane", "-p", "-t", "quota-viewer"],
                        )
                        .1
                    },
                    picker_is_open,
                );
                let settings = settings_marker(&socket, &scratch, "viewed");
                let fleet = picker_marker(&socket, &scratch, "viewed");
                let status = rendered_status(&socket, &scratch, &clicked);
                assert!(
                    tmux(
                        &socket,
                        &scratch,
                        &["send-keys", "-t", "quota-viewer", "Escape"]
                    )
                    .0
                );
                (picker, settings, fleet, status)
            });
            let output =
                picker_invocation(&socket, &scratch, &root, &config, &caller_pane, &clicked);
            assert_eq!(
                output.status.code(),
                Some(0),
                "picker: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            driver.join().expect("picker marker driver")
        });
    assert!(picker_is_open(&picker), "{picker}");
    assert!(
        settings_during_picker.is_empty(),
        "{settings_during_picker:?}"
    );
    assert!(
        picker_during_picker.parse::<i64>().is_ok(),
        "{picker_during_picker:?}"
    );
    assert!(picker_status.contains(&picker_selected), "{picker_status}");
    assert!(
        !picker_status.contains(&settings_selected),
        "{picker_status}"
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &["resize-window", "-t", "quota-viewer", "-x", "90", "-y", "5"]
        )
        .0
    );
    wait_for(
        "base-height-minus-one settings client",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-c", &clicked, "#{client_height}"],
            )
            .1
        },
        |seen| seen.trim() == "5",
    );
    let refused = settings_invocation(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        None,
    );
    assert_eq!(refused.status.code(), Some(1));
    let error = String::from_utf8_lossy(&refused.stderr);
    assert!(
        error.contains("this terminal is 90x5; settings needs") && error.contains("x6"),
        "{error}"
    );
    assert!(
        !tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0,
        "the original base refusal remains side-effect free"
    );
    assert!(settings_marker(&socket, &scratch, "viewed").is_empty());
    assert!(
        picker_marker(&socket, &scratch, "viewed")
            .parse::<i64>()
            .is_ok()
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "quota-viewer",
                "-x",
                "90",
                "-y",
                "40"
            ]
        )
        .0
    );
    wait_for(
        "settings client restored for watchdog expiry",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-c", &clicked, "#{client_height}"],
            )
            .1
        },
        |seen| seen.trim() == "40",
    );
    let _ = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "quota-viewer",
        "quota-other",
        "Client quotas...",
        "Escape",
    );
    assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
    assert!(
        settings_marker(&socket, &scratch, "viewed")
            .parse::<i64>()
            .is_ok()
    );
    let meta_dir = root.join("sessions/viewed");
    // Keep this fixture under the test suite's kill-on-Drop owner: a panic in
    // the expiry assertion must not leave this newly spawned watchdog behind.
    let mut watchdog: super::cli::OwnedChild = ae()
        .arg("_watchdog-run")
        .arg(&meta_dir)
        .args([
            "--interval",
            "1",
            "--quiet-beat-ms",
            "10",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .stdout(fs::File::create(scratch.join("expiry-watchdog.out")).expect("stdout sink"))
        .stderr(fs::File::create(scratch.join("expiry-watchdog.err")).expect("stderr sink"))
        .spawn()
        .expect("the expiry watchdog starts");
    wait_for(
        "watchdog expiry of an escaped settings marker",
        || settings_marker(&socket, &scratch, "viewed"),
        str::is_empty,
    );
    let _ = watchdog.kill();
    watchdog.wait().expect("the expiry watchdog is reaped");

    assert!(
        tmux(
            &socket,
            &scratch,
            &["resize-window", "-t", "quota-viewer", "-x", "90", "-y", "6"]
        )
        .0
    );
    wait_for(
        "exact-base-height settings client",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-c", &clicked, "#{client_height}"],
            )
            .1
        },
        |seen| seen.trim() == "6",
    );
    let degraded = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "quota-viewer",
        "quota-other",
        "+2r +0c",
        "s",
    );
    assert!(degraded.contains("Start orchestrator"), "{degraded}");
    assert!(degraded.contains("+2r"), "{degraded}");
    assert!(degraded.contains("+0c"), "{degraded}");
    assert!(!degraded.contains("Client quotas..."), "{degraded}");
    wait_for(
        "orchestrator from exact-height degraded settings",
        || {
            tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"])
                .0
                .to_string()
        },
        |seen| seen == "true",
    );
    assert!(tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0);
    assert!(settings_marker(&socket, &scratch, "viewed").is_empty());
    assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
    assert!(!untouched.is_empty());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real settings-entry to quota-dialog to Close lifecycle story"
)]
fn settings_quota_entry_opens_the_per_window_dialog_and_close_dismisses_it() {
    let scratch = scratch("settings-quota-dialog");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the quota dialog flow cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let other_project = scratch.join("other-project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    write_settings_quota_overlay(
        &project,
        concat!(
            "[clients]\n",
            "menu-claude = claude config_home=$HOME/.menu-claude\n",
            "menu-grok = grok\n",
            "[profiles]\n",
            "menu-supported = menu-claude\n",
            "menu-unsupported = menu-grok\n",
        ),
    );
    // A SECOND ae session with a DISTINCT overlay: the dialog must read the
    // invoking session's overlay, not an arbitrary or first one ("other" sorts
    // before "viewed", so an alphabetical grab would surface other-claude).
    assert!(fs::create_dir_all(&other_project).is_ok());
    write_settings_quota_overlay(
        &other_project,
        "[clients]\nother-claude = claude config_home=$HOME/.other-claude\n[profiles]\nother-profile = other-claude\n",
    );
    let now = ae::time::Timestamp::now().epoch();
    write_settings_claude_quota(&scratch.join(".menu-claude"), 82, now);
    write_settings_claude_quota(&scratch.join(".other-claude"), 11, now);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    launch_ae_session(&socket, &scratch, &root, &other_project, &config, "other");
    let clicked = nested_client(&socket, &scratch, "viewed", "dialog-viewer");
    let untouched = nested_client(&socket, &scratch, "viewed", "dialog-other");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &clicked, "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "dialog-viewer",
                "-x",
                "90",
                "-y",
                "40"
            ]
        )
        .0
    );
    wait_for(
        "wide dialog client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &clicked,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "90x40",
    );

    let (settings_seen, dialog_seen) = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let settings = wait_for(
                "settings quota entry",
                || {
                    tmux(
                        &socket,
                        &scratch,
                        &["capture-pane", "-p", "-t", "dialog-viewer"],
                    )
                    .1
                },
                |seen| seen.contains("settings") && seen.contains("Client quotas..."),
            );
            assert!(
                !settings.contains("Session 5h"),
                "no inline quota rows behind the entry: {settings}"
            );
            // Mutate the invoking session's quota AFTER settings is on screen:
            // the dialog must show this fresh value, proving the dialog-time
            // reread — and the other session's overlay must stay invisible.
            write_settings_claude_quota(
                &scratch.join(".menu-claude"),
                83,
                ae::time::Timestamp::now().epoch(),
            );
            assert!(
                tmux(
                    &socket,
                    &scratch,
                    &["send-keys", "-t", "dialog-viewer", "q"]
                )
                .0
            );
            let dialog = wait_for(
                "quota dialog",
                || {
                    tmux(
                        &socket,
                        &scratch,
                        &["capture-pane", "-p", "-t", "dialog-viewer"],
                    )
                    .1
                },
                |seen| seen.contains("Client quotas") && seen.contains("Session 5h"),
            );
            let styled = tmux(
                &socket,
                &scratch,
                &["capture-pane", "-e", "-p", "-t", "dialog-viewer"],
            )
            .1;
            assert!(
                styled
                    .lines()
                    .any(|line| line.contains("Session 5h") && line.contains('\u{1b}')),
                "the Low window row carries its own style past tmux: {styled:?}"
            );
            assert!(
                settings_marker(&socket, &scratch, "viewed").is_empty(),
                "choosing the entry clears the settings marker"
            );
            assert!(
                tmux(
                    &socket,
                    &scratch,
                    &["send-keys", "-t", "dialog-viewer", "c"]
                )
                .0
            );
            let closed = wait_for(
                "closed quota dialog",
                || {
                    tmux(
                        &socket,
                        &scratch,
                        &["capture-pane", "-p", "-t", "dialog-viewer"],
                    )
                    .1
                },
                |seen| !seen.contains("Client quotas"),
            );
            assert!(!closed.contains("Client quotas..."), "{closed}");
            (settings, dialog)
        });
        let output = settings_invocation(
            &socket,
            &scratch,
            &root,
            &config,
            &caller_pane,
            &clicked,
            None,
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "settings: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        driver.join().expect("quota dialog key driver")
    });
    assert!(
        settings_seen.contains("Start orchestrator"),
        "{settings_seen}"
    );
    assert!(
        dialog_seen.contains("claude · menu-claude"),
        "{dialog_seen}"
    );
    assert!(dialog_seen.contains("menu-supported"), "{dialog_seen}");
    let window = dialog_seen
        .lines()
        .find(|line| line.contains("Session 5h"))
        .unwrap_or_else(|| panic!("the window row draws: {dialog_seen}"));
    assert!(
        window.contains("83%") && !dialog_seen.contains("82%"),
        "the dialog rereads at open time under the invoking overlay: {dialog_seen}"
    );
    assert!(window.contains("low"), "{dialog_seen}");
    assert!(
        !dialog_seen.contains("other-claude") && !dialog_seen.contains("11%"),
        "the other session's overlay never leaks in: {dialog_seen}"
    );
    assert!(!dialog_seen.contains("fresh"), "{dialog_seen}");
    assert!(!dialog_seen.contains("window resets"), "{dialog_seen}");
    assert!(!dialog_seen.contains(" | "), "{dialog_seen}");
    assert!(
        dialog_seen.contains("this client reports no quota"),
        "{dialog_seen}"
    );
    assert!(dialog_seen.contains("Close"), "{dialog_seen}");
    assert!(
        !dialog_seen.contains("Start orchestrator"),
        "the dialog carries no settings action: {dialog_seen}"
    );
    assert!(
        !tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0,
        "opening quota never acted"
    );
    assert!(settings_marker(&socket, &scratch, "viewed").is_empty());
    assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
    assert!(!untouched.is_empty());
}

/// The meta record one launched session persisted, or nothing when it did not.
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture reading its own scratch directory; the capability boundary is about what PRODUCT code may reach"
)]
fn session_meta(root: &Path, session: &str) -> String {
    fs::read_to_string(root.join("sessions").join(session).join("meta")).unwrap_or_default()
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one private-tmux unaware-settings story: pinned launch, menu draw, dialog refusal"
)]
fn settings_quota_unaware_session_draws_no_quota_entry_and_refuses_the_dialog() {
    let scratch = scratch("settings-unaware");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the unaware settings surface cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    // `quota = off` pinned at launch: the session meta carries the pin.
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\norchestrator = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nquota = off\n",
        )
        .is_ok()
    );
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    let meta = session_meta(&root, "viewed");
    assert!(
        meta.contains("quota=off\n"),
        "the unaware settings case starts from a pinned quota=off: {meta}"
    );
    let clicked = nested_client(&socket, &scratch, "viewed", "unaware-viewer");
    let untouched = nested_client(&socket, &scratch, "viewed", "unaware-other");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &clicked, "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "unaware-viewer",
                "-x",
                "90",
                "-y",
                "40"
            ]
        )
        .0
    );
    wait_for(
        "medium unaware settings client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &clicked,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "90x40",
    );

    // The settings menu is the base control menu: no quota entry row anywhere.
    let seen = choose_settings_row(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        "unaware-viewer",
        "unaware-other",
        "Start orchestrator",
        "Escape",
    );
    assert!(seen.contains("Start orchestrator"), "{seen}");
    // The entry label is the observable: a whole-capture word sweep is
    // impossible here because the worktree path itself (`ae-wt/quotaaware`)
    // echoes in the pane behind the menu. The render unit tests own the
    // case-insensitive word sweep over the documents themselves.
    assert!(
        !seen.contains("Client quotas..."),
        "unaware settings carries no quota entry row: {seen}"
    );

    // The hand-built continuation refuses instead of drawing. The closer
    // driver keeps this hang-free in both worlds: with the refusal the
    // invocation exits at once; if a dialog ever draws (the gate deleted),
    // Close dismisses it so the exit code — not a timeout — is the verdict.
    let tail = dialog_identity(&socket, &scratch, "viewed", &clicked);
    let done = std::sync::atomic::AtomicBool::new(false);
    let output = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(15);
            while !done.load(std::sync::atomic::Ordering::Relaxed) && Instant::now() < deadline {
                let seen = tmux(
                    &socket,
                    &scratch,
                    &["capture-pane", "-p", "-t", "unaware-viewer"],
                )
                .1;
                if seen.contains("Client quotas") {
                    assert!(
                        tmux(
                            &socket,
                            &scratch,
                            &["send-keys", "-t", "unaware-viewer", "c"]
                        )
                        .0
                    );
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let output =
            quota_dialog_invocation_command(&socket, &scratch, &root, &config, &caller_pane, &tail)
                .output()
                .unwrap_or_else(|error| panic!("the quota dialog invocation runs: {error}"));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        output
    });
    assert_eq!(
        output.status.code(),
        Some(1),
        "unaware dialog refuses: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("quota awareness is off"),
        "the refusal names the toggle: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!untouched.is_empty());
}

#[test]
fn quota_dialog_window_indent_survives_a_real_centred_menu_draw() {
    let scratch = scratch("quota-indent");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so menu indentation cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let staged = stage(&socket, &main);
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let menu = ae::tmux::Menu {
        title: "Client quotas".to_owned(),
        title_style: String::new(),
        items: vec![
            ae::tmux::MenuItem {
                label: "claude / ~/.claude".to_owned(),
                key: String::new(),
                action: ae::tmux::MenuAction::Disabled,
            },
            ae::tmux::MenuItem {
                label: "  session 5h | 39%".to_owned(),
                key: String::new(),
                action: ae::tmux::MenuAction::Disabled,
            },
            ae::tmux::MenuItem {
                label: "Close".to_owned(),
                key: "c".to_owned(),
                action: ae::tmux::MenuAction::Run(String::new()),
            },
        ],
    };
    let argv = ae::tmux::display_menu_centred_args(
        &server,
        &staged.client,
        &staged.home_pane,
        &menu,
        false,
    );
    let drawn = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let seen = wait_for(
                "indented quota menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |seen| seen.contains("session 5h") && seen.contains("Close"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "Escape"]).0);
            seen
        });
        let (succeeded, _) = run_tmux(&argv, &main);
        assert!(succeeded, "tmux refused the centred indent probe");
        driver.join().expect("indent key driver")
    });
    assert!(
        drawn.contains("  session 5h"),
        "two-space window indent survives display-menu: {drawn:?}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one direct-terminal settings geometry proof across wide and base-width clients"
)]
fn settings_menu_uses_client_right_geometry_from_either_split_pane() {
    let scratch = scratch("settings-right-geometry");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so direct settings geometry cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    write_settings_quota_overlay(
        &project,
        concat!(
            "[clients]\n",
            "menu-claude = claude config_home=$HOME/.menu-claude\n",
            "menu-grok = grok\n",
            "[profiles]\n",
            "menu-supported = menu-claude\n",
            "menu-unsupported = menu-grok\n",
        ),
    );
    let now = ae::time::Timestamp::now().epoch();
    write_settings_claude_quota(&scratch.join(".menu-claude"), 82, now);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["split-window", "-d", "-h", "-t", "viewed"],
        )
        .0,
        "the settings target has a left and right pane"
    );

    let full_right = draw_direct_settings_menu(
        &socket,
        &scratch,
        &root,
        &config,
        100,
        true,
        "full-right",
        "Client quotas...",
    );
    let full_left = draw_direct_settings_menu(
        &socket,
        &scratch,
        &root,
        &config,
        100,
        false,
        "full-left",
        "Client quotas...",
    );
    // The concise quota entry shares the base menu's 26-column width, so it
    // remains visible at the narrowest terminal that can draw settings.
    let narrow_right = draw_direct_settings_menu(
        &socket,
        &scratch,
        &root,
        &config,
        30,
        true,
        "narrow-right",
        "Client quotas...",
    );
    let narrow_left = draw_direct_settings_menu(
        &socket,
        &scratch,
        &root,
        &config,
        30,
        false,
        "narrow-left",
        "Client quotas...",
    );

    assert!(
        String::from_utf8_lossy(&full_right.raw).contains("Client quotas..."),
        "the 100-column branch is full: {:?}",
        full_right.raw
    );
    assert!(
        String::from_utf8_lossy(&narrow_right.raw).contains("Client quotas..."),
        "the 30-column branch keeps the concise entry: {:?}",
        narrow_right.raw
    );
    assert_direct_menu_geometry(full_right.geometry, 100, 26);
    assert_direct_menu_geometry(narrow_right.geometry, 30, 26);
    assert_direct_menu_geometry(full_left.geometry, 100, 26);
    assert_direct_menu_geometry(narrow_left.geometry, 30, 26);
}

#[test]
fn quota_dialog_draws_centred_with_indented_windows_from_either_split_pane() {
    let scratch = scratch("quota-dialog-centred");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so dialog centring cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    write_settings_quota_overlay(
        &project,
        concat!(
            "[clients]\n",
            "menu-claude = claude config_home=$HOME/.menu-claude\n",
            "menu-grok = grok\n",
            "[profiles]\n",
            "menu-supported = menu-claude\n",
            "menu-unsupported = menu-grok\n",
        ),
    );
    let now = ae::time::Timestamp::now().epoch();
    write_settings_claude_quota(&scratch.join(".menu-claude"), 82, now);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["split-window", "-d", "-h", "-t", "viewed"],
        )
        .0,
        "the dialog target has a left and right pane"
    );

    let dialog_right =
        draw_direct_quota_dialog(&socket, &scratch, &root, &config, 100, true, "right");
    let dialog_left =
        draw_direct_quota_dialog(&socket, &scratch, &root, &config, 100, false, "left");
    for (side, drawn) in [("right", &dialog_right), ("left", &dialog_left)] {
        let text = String::from_utf8_lossy(&drawn.raw);
        assert!(text.contains("claude · menu-claude"), "{side}: {text:?}");
        assert!(
            text.contains("  Session 5h") && text.contains("82%"),
            "{side} keeps the two-space window indent in raw terminal bytes: {text:?}"
        );
        assert!(
            text.contains("this client reports no quota"),
            "{side}: {text:?}"
        );
        assert!(text.contains("Close"), "{side}: {text:?}");
        assert_direct_dialog_centred(drawn.geometry, 100);
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real replaced-client, replaced-server and malformed-identity refusal story"
)]
// TEST DEBT, stated not hidden: every pid/start/session mutation here happens
// BEFORE process invocation, so moving prove_quota_dialog_clicker back to the
// build round leaves this test GREEN. It proves the reproof EXISTS; it does not
// prove it sits at the final boundary. The missing test is a deterministic
// after-build/before-proof interleaving — at minimum switching the same client
// session between the two observations inside one invocation.
fn quota_dialog_reproves_client_server_and_session_before_drawing() {
    let scratch = scratch("quota-dialog-identity");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so dialog identity cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    // A real quota source behind the dialog: without one the unavailable
    // fallback menu is small enough to fit the shrunk client below, and a
    // refusal test would draw instead.
    let root = scratch.join("state");
    let config = scratch.join("config");
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\nmenu-supported = menu-claude\n\n[roster]\nlead = idle\norchestrator = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n[clients]\nmenu-claude = claude config_home=$HOME/.menu-claude\n",
        )
        .is_ok()
    );
    assert!(fs::create_dir_all(root.join("sessions")).is_ok());
    write_settings_claude_quota(
        &scratch.join(".menu-claude"),
        82,
        ae::time::Timestamp::now().epoch(),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "new-session",
                "-d",
                "-s",
                "forrest",
                "-x",
                "80",
                "-y",
                "24",
                "exec sleep 600"
            ]
        )
        .0
    );
    let client = nested_client(&socket, &scratch, "forrest", "identity-viewer");
    let record = record_client(&socket, &scratch, "identity-viewer");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &client, "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let real = dialog_identity(&socket, &scratch, "forrest", &client);
    let value = |flag: &str| {
        real.iter()
            .skip_while(|word| word.as_str() != flag)
            .nth(1)
            .unwrap_or_else(|| panic!("captured {flag}"))
            .clone()
    };
    let forged = |flag: &str, replacement: String| {
        let mut tail = real.clone();
        let slot = tail
            .iter()
            .position(|word| word == flag)
            .unwrap_or_else(|| panic!("captured {flag}"));
        tail[slot + 1] = replacement;
        tail
    };
    // A decimal-but-wrong pid is a REPLACEMENT, not a typo: refused after the
    // client resolves, never drawn for.
    let replaced_client = forged("--client-pid", format!("{}0", value("--client-pid")));
    let output = quota_dialog_invocation_command(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &replaced_client,
    )
    .output()
    .expect("the replaced-client invocation runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("client was replaced"),
        "replaced client: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replaced_server = forged("--server-pid", format!("{}0", value("--server-pid")));
    let output = quota_dialog_invocation_command(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &replaced_server,
    )
    .output()
    .expect("the replaced-server invocation runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("server was replaced"),
        "replaced server: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A non-decimal pid never reaches the server: the grammar refuses it.
    let from = recorded(&record);
    let malformed = forged("--client-pid", "nope".to_owned());
    let output = quota_dialog_invocation_command(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &malformed,
    )
    .output()
    .expect("the malformed invocation runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("is not a decimal"),
        "malformed pid: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The parse refusal reaches the client.
    wait_drawn(&record, from, "invocation was refused");
    // A replaced server that kept its pid but not its start time is still a
    // replacement: the start comparison is load-bearing, not decorative.
    let restarted = forged("--server-start", format!("{}0", value("--server-start")));
    let output = quota_dialog_invocation_command(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &restarted,
    )
    .output()
    .expect("the restarted-server invocation runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("server was replaced"),
        "restarted server: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The same client on another session reads another overlay: switching
    // session between the menu and the continuation refuses, never draws for
    // the captured session.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "new-session",
                "-d",
                "-s",
                "second",
                "-x",
                "80",
                "-y",
                "24",
                "exec sleep 600"
            ]
        )
        .0
    );
    let captured = dialog_identity(&socket, &scratch, "forrest", &client);
    assert!(
        tmux(
            &socket,
            &scratch,
            &["switch-client", "-c", &client, "-t", "second"]
        )
        .0,
        "the client switches session after the capture"
    );
    let output =
        quota_dialog_invocation_command(&socket, &scratch, &root, &config, &caller_pane, &captured)
            .output()
            .expect("the switched-session invocation runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("switched session"),
        "switched session: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A well-formed but vanished client reports and draws nothing.
    let mut vanished = real.clone();
    let slot = vanished
        .iter()
        .position(|word| word == "--client")
        .expect("captured --client");
    vanished[slot + 1] = "/dev/ttys000-vanished".to_owned();
    let output =
        quota_dialog_invocation_command(&socket, &scratch, &root, &config, &caller_pane, &vanished)
            .output()
            .expect("the vanished-client invocation runs");
    assert_eq!(output.status.code(), Some(1));
    let silent = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "identity-viewer"],
    )
    .1;
    assert!(
        !silent.contains("vanished"),
        "a vanished clicker hears nothing: {silent:?}"
    );
    // The fit proof reads the LIVE dimensions from the proof round: shrink the
    // client's own terminal after every capture so far, then re-capture. (The
    // client follows the attach terminal's window, not the viewed session's.)
    //
    // TEST DEBT, stated not hidden: the shrink lands BEFORE invocation, so the
    // build round and the proof round both see 40x8; reverting the fit check to
    // the build-round dimensions stays GREEN. It proves the fit check runs; it
    // does not prove it reads the PROOF-round dimensions. The missing test
    // resizes after the build observation and before the proof, with the old
    // build dimensions RED and the final live dimensions GREEN.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "identity-viewer",
                "-x",
                "40",
                "-y",
                "8"
            ]
        )
        .0
    );
    wait_for(
        "shrunk dialog client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &client,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "40x8",
    );
    // Proof precedes fit: a replaced clicker on a too-small client reports the
    // replacement, not the size. (Fit-first code answers "quota needs" here.)
    let small = dialog_identity(&socket, &scratch, "second", &client);
    let replaced_small = {
        let mut tail = small.clone();
        let slot = tail
            .iter()
            .position(|word| word == "--client-pid")
            .expect("captured --client-pid");
        tail[slot + 1] = format!("{}0", tail[slot + 1]);
        tail
    };
    let output = quota_dialog_invocation_command(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &replaced_small,
    )
    .output()
    .expect("the replaced small-client invocation runs");
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("was replaced"), "replacement first: {error}");
    assert!(
        !error.contains("quota needs"),
        "no size report first: {error}"
    );
    // A too-small client reports its live size and draws nothing.
    let from = recorded(&record);
    let output =
        quota_dialog_invocation_command(&socket, &scratch, &root, &config, &caller_pane, &small)
            .output()
            .expect("the small-client invocation runs");
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("this terminal is 40x8; quota needs"),
        "live size reported: {error}"
    );
    let viewer = wait_drawn(&record, from, "this terminal is 40x8");
    assert!(
        !viewer.contains("Client quotas"),
        "no refusal drew a dialog: {viewer}"
    );
}

#[test]
fn quota_dialog_switched_session_refusal_says_why_on_the_invoking_client() {
    let scratch = scratch("quota-dialog-audible");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the audible refusal cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    // Quota-aware by default (no pin, no knob): the refusal below is the
    // session reproof's, never the awareness gate's.
    let root = scratch.join("state");
    let config = scratch.join("config");
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\norchestrator = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    assert!(fs::create_dir_all(root.join("sessions")).is_ok());
    for session in ["forrest", "second"] {
        assert!(
            tmux(
                &socket,
                &scratch,
                &["new-session", "-d", "-s", session, "exec sleep 600"],
            )
            .0
        );
    }
    let client = nested_client(&socket, &scratch, "forrest", "audible-viewer");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &client, "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    // Capture on `forrest`, then switch: the continuation's proof round meets
    // a live same-pid client on another session — the human's click-away shape.
    let captured = dialog_identity(&socket, &scratch, "forrest", &client);
    let record = record_client(&socket, &scratch, "audible-viewer");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["switch-client", "-c", &client, "-t", "second"]
        )
        .0,
        "the client switches session after the capture"
    );
    let output =
        quota_dialog_invocation_command(&socket, &scratch, &root, &config, &caller_pane, &captured)
            .output()
            .expect("the switched-session invocation runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "the refusal keeps its exit code: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("switched session"),
        "stderr names the switch: {error}"
    );
    // ae has SENT the message when it exits; the client draws it later, so the
    // proof is the client's own record, not a capture raced against that draw.
    let viewer = wait_drawn(&record, 0, "switched session");
    assert!(
        !viewer.contains("Client quotas"),
        "no refusal drew a dialog: {viewer:?}"
    );
}

#[test]
fn competing_menu_markers_never_leave_both_options_set() {
    let scratch = scratch("menu-marker-race");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the marker queue cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    assert!(
        tmux(
            &socket,
            &scratch,
            &["new-session", "-d", "-s", "viewed", "exec sleep 600"]
        )
        .0
    );
    let session_id = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "viewed", "#{session_id}"],
    )
    .1
    .trim()
    .to_owned();
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let picker_race = scratch.join("picker-race");
    let settings_race = scratch.join("settings-race");
    assert!(fs::create_dir_all(&picker_race).is_ok());
    assert!(fs::create_dir_all(&settings_race).is_ok());
    for round in 0..64 {
        let picker = ae::tmux::replace_session_option_args(
            &server,
            &session_id,
            ae::theme::SETTINGS_OPEN_OPTION,
            ae::theme::MENU_OPEN_OPTION,
            &format!("picker-{round}"),
        );
        let settings = ae::tmux::replace_session_option_args(
            &server,
            &session_id,
            ae::theme::MENU_OPEN_OPTION,
            ae::theme::SETTINGS_OPEN_OPTION,
            &format!("settings-{round}"),
        );
        let barrier = std::sync::Barrier::new(3);
        let (picker_ok, settings_ok) = std::thread::scope(|scope| {
            let picker_run = scope.spawn(|| {
                barrier.wait();
                run_tmux(&picker, &picker_race).0
            });
            let settings_run = scope.spawn(|| {
                barrier.wait();
                run_tmux(&settings, &settings_race).0
            });
            barrier.wait();
            (
                picker_run.join().expect("picker marker command"),
                settings_run.join().expect("settings marker command"),
            )
        });
        assert!(picker_ok && settings_ok, "round {round}");
        let picker = picker_marker(&socket, &scratch, "viewed");
        let settings = settings_marker(&socket, &scratch, "viewed");
        assert_ne!(
            picker.is_empty(),
            settings.is_empty(),
            "round {round}: {picker:?} {settings:?}"
        );
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real two-client active-menu and marker lifecycle story"
)]
fn a_picker_on_a_second_client_takes_the_only_marker_while_settings_remains_active() {
    let scratch = scratch("active-second-menu");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so an active second menu cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    let clicked = nested_client(&socket, &scratch, "viewed", "active-second-viewer");
    let picker_client = nested_client(&socket, &scratch, "viewed", "active-picker-viewer");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "viewed", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let selected_style = format!(
        "#[bg={} fg={}]",
        ae::theme::Palette::DARCULA.selected,
        ae::theme::Palette::DARCULA.selected_ink,
    );
    let settings_selected = format!("#[range=user|ae-settings]{selected_style} ⚙ #[norange]");
    let picker_selected = format!("#[range=user|ae]{selected_style}");

    std::thread::scope(|scope| {
        let settings_run = scope.spawn(|| {
            settings_invocation(
                &socket,
                &scratch,
                &root,
                &config,
                &caller_pane,
                &clicked,
                None,
            )
        });
        let settings_menu = wait_for(
            "active settings menu",
            || {
                tmux(
                    &socket,
                    &scratch,
                    &["capture-pane", "-p", "-t", "active-second-viewer"],
                )
                .1
            },
            |seen| seen.contains("ae settings") && seen.contains("orchestrator"),
        );
        assert!(settings_menu.contains("ae settings"), "{settings_menu}");
        assert!(
            settings_marker(&socket, &scratch, "viewed")
                .parse::<i64>()
                .is_ok()
        );
        assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
        let settings_status = rendered_status(&socket, &scratch, &clicked);
        assert!(
            settings_status.contains(&settings_selected),
            "{settings_status}"
        );
        assert!(
            !settings_status.contains(&picker_selected),
            "{settings_status}"
        );

        let picker_driver = scope.spawn(|| {
            let menu = wait_for(
                "picker on the second client while settings remains active",
                || {
                    tmux(
                        &socket,
                        &scratch,
                        &["capture-pane", "-p", "-t", "active-picker-viewer"],
                    )
                    .1
                },
                picker_is_open,
            );
            let settings_pane = tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "active-second-viewer"],
            )
            .1;
            let settings = settings_marker(&socket, &scratch, "viewed");
            let picker = picker_marker(&socket, &scratch, "viewed");
            let status = rendered_status(&socket, &scratch, &picker_client);
            assert!(
                tmux(
                    &socket,
                    &scratch,
                    &["send-keys", "-t", "active-picker-viewer", "Escape"],
                )
                .0
            );
            (menu, settings_pane, settings, picker, status)
        });
        let picker_output = picker_invocation(
            &socket,
            &scratch,
            &root,
            &config,
            &caller_pane,
            &picker_client,
        );
        let (picker_menu, settings_pane, settings, picker, status) =
            picker_driver.join().expect("active second-menu driver");
        assert!(
            tmux(
                &socket,
                &scratch,
                &["send-keys", "-t", "active-second-viewer", "Escape"],
            )
            .0
        );
        let settings_output = settings_run.join().expect("active settings invocation");
        assert_eq!(
            settings_output.status.code(),
            Some(0),
            "{settings_output:?}"
        );
        assert_eq!(picker_output.status.code(), Some(0), "{picker_output:?}");
        assert!(picker_is_open(&picker_menu), "{picker_menu}");
        assert!(settings_pane.contains("ae settings"), "{settings_pane}");
        assert!(settings.is_empty(), "{settings:?}");
        assert!(picker.parse::<i64>().is_ok(), "{picker:?}");
        assert!(status.contains(&picker_selected), "{status}");
        assert!(!status.contains(&settings_selected), "{status}");
    });
}

#[test]
fn settings_draw_failure_retracts_its_marker_on_a_surviving_session() {
    let scratch = scratch("settings-draw-failure");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so settings draw failure cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    let clicked = nested_client(&socket, &scratch, "viewed", "draw-failure-viewer");
    let caller_pane = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "viewed", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    // Detach only after the atomic marker publish. The session survives with
    // its marker set, while display-menu deterministically loses its client.
    let hook = format!("if-shell -F '#{{@ae_settings_open}}' 'detach-client -t {clicked}' ''");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-hook", "-g", "after-set-option", &hook],
        )
        .0
    );
    let output = settings_invocation(
        &socket,
        &scratch,
        &root,
        &config,
        &caller_pane,
        &clicked,
        None,
    );
    assert_eq!(output.status.code(), Some(i32::from(ae::EXIT_UNAVAILABLE)));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("tmux refused to draw settings"),
        "{output:?}"
    );
    assert!(settings_marker(&socket, &scratch, "viewed").is_empty());
    assert!(picker_marker(&socket, &scratch, "viewed").is_empty());
    assert!(
        !tmux(&socket, &scratch, &["list-clients", "-F", "#{client_name}"])
            .1
            .lines()
            .any(|name| name == clicked),
        "the hook removed the exact client before draw"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real settings-range geometry, render, click and Cancel story"
)]
fn settings_range_measures_renders_clicks_and_cancels_on_the_exact_client() {
    let scratch = scratch("settings-real-range");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the settings range cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_settings_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "viewed");
    let clicked = nested_client(&socket, &scratch, "viewed", "settings-clicked");
    let untouched = nested_client(&socket, &scratch, "viewed", "settings-untouched");

    let bare = measured_cursor_width(&socket, &scratch, "width-bare-gear", "printf '⚙'; sleep 10");
    let ascii = measured_cursor_width(&socket, &scratch, "width-ascii", "printf '*'; sleep 10");
    let emoji = measured_cursor_width(
        &socket,
        &scratch,
        "width-emoji-gear",
        "printf '⚙️'; sleep 10",
    );
    eprintln!(
        "tmux settings width receipt: bare U+2699={bare}|ASCII *={ascii}|U+2699+FE0F={emoji}"
    );
    assert_eq!(
        (bare.as_str(), ascii.as_str(), emoji.as_str()),
        ("1", "1", "2")
    );
    let icons_format = ae::theme::status_line_one(&ae::theme::Look::DEFAULT);
    assert!(icons_format.contains(
        "#[range=user|ae-settings]#{?@ae_settings_open,#[bg=#214283 fg=#A9B7C6],} ⚙ #[norange]"
    ));
    assert!(
        !icons_format.contains('\u{fe0f}'),
        "settings uses bare U+2699"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "viewed",
                ae::theme::VERSION_OPTION,
                "ae 2099.1.2",
            ],
        )
        .0
    );
    let wide = rendered_status(&socket, &scratch, &clicked);
    assert!(
        wide.contains("#[range=user|ae-settings] ⚙ #[norange]"),
        "{wide}"
    );
    assert!(!wide.contains("2099.1.2"), "{wide}");

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-qu",
                "-t",
                "viewed",
                ae::theme::VERSION_OPTION
            ],
        )
        .0
    );
    let missing = rendered_status(&socket, &scratch, &clicked);
    assert!(
        missing.contains("#[range=user|ae-settings] ⚙ #[norange]"),
        "{missing}"
    );
    assert!(!missing.contains("2099.1.2"), "{missing}");

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "settings-clicked",
                "-x",
                "80",
                "-y",
                "40"
            ],
        )
        .0
    );
    wait_for(
        "narrow settings client",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-c", &clicked, "#{client_width}"],
            )
            .1
        },
        |seen| seen.trim() == "80",
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "viewed",
                ae::theme::VERSION_OPTION,
                "ae 2099.1.2",
            ],
        )
        .0
    );
    let narrow = rendered_status(&socket, &scratch, &clicked);
    assert!(
        narrow.contains("#[range=user|ae-settings] ⚙ #[norange]"),
        "{narrow}"
    );
    assert!(!narrow.contains("2099.1.2"), "{narrow}");

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "settings-clicked",
                "-x",
                "140",
                "-y",
                "40"
            ],
        )
        .0
    );
    wait_for(
        "wide ASCII settings client",
        || {
            tmux(
                &socket,
                &scratch,
                &["display-message", "-p", "-c", &clicked, "#{client_width}"],
            )
            .1
        },
        |seen| seen.trim() == "140",
    );
    let ascii_format = ae::theme::status_line_one(&ae::theme::Look::read("off", "", "", ""));
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "viewed",
                "status-format[1]",
                &ascii_format
            ],
        )
        .0
    );
    let ascii = rendered_status(&socket, &scratch, &clicked);
    assert!(
        ascii.contains("#[range=user|ae-settings] * #[norange]"),
        "{ascii}"
    );
    assert!(!ascii.contains("2099.1.2"), "{ascii}");

    // Put only the real range at a deterministic coordinate while retaining
    // the launch-installed bindings. Left click Starts; right click reaches
    // Pause confirmation, whose Cancel must preserve the target exactly.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "viewed",
                "status-format[1]",
                "#[range=user|ae-settings] ⚙ #[norange]",
            ],
        )
        .0
    );
    click_status(&socket, &scratch, "settings-clicked", &clicked, 0, 1);
    wait_for(
        "settings from real left click",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-clicked"],
            )
            .1
        },
        |seen| seen.contains("ae 2099.1.2 settings") && seen.contains("Start orchestrator"),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "settings-clicked", "s"]
        )
        .0
    );
    let role_dir = root.join("sessions/orchestrator");
    wait_for(
        "orchestrator after left-click Start",
        || {
            format!(
                "{}|{:?}",
                tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0,
                ae::meta::meta_agent_role(&meta_bytes(&role_dir))
            )
        },
        |seen| seen == "true|Role",
    );
    wait_for(
        "left-click Start completion",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-clicked"],
            )
            .1
        },
        |seen| seen.contains("Started orchestrator without switching this client."),
    );
    // The idle seat's start returned before its pane recorded the seat.
    seat_recorded(
        |file| scratch_text(&role_dir, file),
        Instant::now() + PANE_WAIT,
    );
    let before_cancel = meta_bytes(&role_dir);

    click_status(&socket, &scratch, "settings-clicked", &clicked, 2, 3);
    wait_for(
        "settings Pause from real right click",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-clicked"],
            )
            .1
        },
        |seen| seen.contains("ae 2099.1.2 settings") && seen.contains("Pause orchestrator"),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "settings-clicked", "p"]
        )
        .0
    );
    wait_for(
        "Pause confirmation",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-clicked"],
            )
            .1
        },
        |seen| seen.contains("Pause orchestrator 'orchestrator'?") && seen.contains("PRESERVED"),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "settings-clicked", "c"]
        )
        .0
    );
    wait_for(
        "Pause cancellation",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "settings-clicked"],
            )
            .1
        },
        |seen| !seen.contains("Pause orchestrator 'orchestrator'?"),
    );
    assert!(tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0);
    assert_eq!(meta_bytes(&role_dir), before_cancel);
    let other = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "settings-untouched"],
    )
    .1;
    assert!(
        !other.contains("ae settings") && !other.contains("Pause orchestrator"),
        "{other}"
    );

    // The click must meet the status line as drawn at the NEW size, so that
    // line names the size it was drawn at; the range stays at columns 0-2.
    let record = record_client(&socket, &scratch, "settings-clicked");
    let sized = "#[range=user|ae-settings] ⚙ #[norange] at #{client_width}x#{client_height}";
    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-t", "viewed", "status-format[1]", sized]
        )
        .0
    );
    let from = recorded(&record);
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "resize-window",
                "-t",
                "settings-clicked",
                "-x",
                "20",
                "-y",
                "5"
            ],
        )
        .0
    );
    wait_drawn(&record, from, " at 20x5");
    let from = recorded(&record);
    click_status(&socket, &scratch, "settings-clicked", &clicked, 0, 2);
    wait_drawn(&record, from, "this terminal is 20x");
    assert!(tmux(&socket, &scratch, &["has-session", "-t", "=orchestrator"]).0);
    assert_eq!(meta_bytes(&role_dir), before_cancel);
    assert!(!untouched.is_empty());
}

/// Launch two sessions with one real client pair, then prove a right-click on
/// the product's installed `ae` status range opens the picker on that client.
/// Paths are inputs to the actual checkout launch and tmux binding, not argv
/// assertions. Each case owns and tears down its private server.
#[allow(
    clippy::too_many_lines,
    reason = "one real-click punctuation-path witness with same-pane client isolation"
)]
fn assert_menu_picker_case(tag: &str, root_name: &str, config_name: &str) {
    let scratch = scratch(tag);
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so a status-range click cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join(root_name);
    let project = scratch.join("project");
    let config = scratch.join(config_name);
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    for session in ["fleet-a", "fleet-b"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "fleet-a",
                "status-format[1]",
                "#[range=user|ae] ≡ #[norange]",
            ],
        )
        .0
    );
    let clicked = nested_client(&socket, &scratch, "fleet-a", "clicked-viewer");
    let untouched = nested_client(&socket, &scratch, "fleet-a", "untouched-viewer");
    let clients = wait_for(
        "two clients on fleet-a's pane",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| {
            seen.lines()
                .filter(|line| line.contains("|fleet-a|"))
                .count()
                == 2
        },
    );
    let clicked_pane = clients
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{clicked}|fleet-a|")))
        .unwrap_or_else(|| panic!("clicked client: {clients}"));
    assert!(
        clients.contains(&format!("{untouched}|fleet-a|{clicked_pane}")),
        "both clients must watch the SAME pane: {clients}"
    );

    click_status(&socket, &scratch, "clicked-viewer", &clicked, 2, 2);
    let menu = wait_for(
        "the fleet menu from a real menu-button click",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| picker_is_open(seen) && seen.contains("fleet-b"),
    );
    assert!(
        menu.contains("fleet-a") && menu.contains("fleet-b"),
        "{menu}"
    );
    let other = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "untouched-viewer"],
    )
    .1;
    assert!(
        !picker_is_open(&other),
        "menu leaked to other client: {other}"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "clicked-viewer", "q"]
        )
        .0
    );
    wait_for(
        "the fleet menu to close",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| !picker_is_open(seen),
    );
}

/// Plain paths establish the control; comma paths exercise the actual binding's
/// quoting while preserving the two-client proof.
#[test]
fn right_clicking_menu_picker_survives_comma_paths() {
    assert_menu_picker_case("status-picker-control", "custom-state", "nondefault.config");
    assert_menu_picker_case("status-picker-comma", "state,comma", "config,comma");
}

/// Plain paths establish the control; closing-brace paths exercise the actual
/// binding's quoting while preserving the two-client proof.
#[test]
fn right_clicking_menu_picker_survives_closing_brace_paths() {
    assert_menu_picker_case(
        "status-picker-control-brace",
        "custom-state",
        "nondefault.config",
    );
    assert_menu_picker_case("status-picker-brace", "state}brace", "config}brace");
}

/// The mnemonic binding carries punctuation-heavy checkout namespace words
/// through its one `run-shell` format layer and targets only the client that
/// pressed it.
#[test]
fn prefix_a_opens_the_picker_on_only_its_nested_client_with_punctuation_paths() {
    let scratch = scratch("hotkey-punctuation");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the picker hotkey cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state,comma}brace");
    let project = scratch.join("project");
    let config = scratch.join("config,comma}brace");
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    for session in ["fleet-a", "fleet-b"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "fleet-b",
                ae::tmux::BRANCH_OPTION,
                "feat | menu\nbad",
            ],
        )
        .0
    );

    let clicked = nested_client(&socket, &scratch, "fleet-a", "clicked-viewer");
    let untouched = nested_client(&socket, &scratch, "fleet-a", "untouched-viewer");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "clicked-viewer", "C-b", "a"],
        )
        .0
    );
    let menu = wait_for(
        "the fleet menu from prefix a",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| picker_is_open(seen) && seen.contains("fleet-b"),
    );
    assert!(menu.contains("prefix a"), "{menu}");
    assert!(menu.contains("feat  menubad"), "sanitized branch: {menu}");
    assert_eq!(
        tmux(
            &socket,
            &scratch,
            &[
                "show-option",
                "-qv",
                "-t",
                "fleet-b",
                ae::tmux::BRANCH_OPTION,
            ],
        )
        .1,
        "feat | menu\nbad\n",
        "the picker reader must not rewrite the raw branch fact"
    );
    let other = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "untouched-viewer"],
    )
    .1;
    assert!(
        !picker_is_open(&other),
        "menu leaked to {untouched}: {other}"
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "clicked-viewer", "q"],
        )
        .0
    );
    assert!(!clicked.is_empty());
}

fn nested_client(socket: &Path, scratch: &Path, session: &str, viewer: &str) -> String {
    // `-u`, here and at every client these tests attach: they assert what the
    // client draws, which presupposes a UTF-8 terminal. With `$TMUX` unset,
    // tmux otherwise takes that from the locale, and a POSIX one draws `_`.
    let attach = format!(
        "exec env -u TMUX tmux -u -S {} attach -t {session}",
        socket.display()
    );
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "new-session",
                "-d",
                "-s",
                viewer,
                "-x",
                "140",
                "-y",
                "40",
                &attach,
            ],
        )
        .0,
        "the nested client in {viewer}"
    );
    client_in(socket, scratch, viewer)
}

/// The name of the client that `viewer`'s pane runs, once it is attached.
///
/// Found by process, never by `#{pane_tty}`: tmux names a client once, after
/// `ttyname(3)`. On macOS that call can fail just after the terminal is created,
/// and the client is then `client-<pid>` for its whole life. The pane's shell
/// must `exec` the client, so that both pids are one.
fn client_in(socket: &Path, dir: &Path, viewer: &str) -> String {
    let pid = tmux(
        socket,
        dir,
        &["display-message", "-p", "-t", viewer, "#{pane_pid}"],
    )
    .1
    .trim()
    .to_owned();
    let row = format!("{pid}|");
    let listed = wait_for(
        &format!("the client in {viewer}, pid {pid}"),
        || {
            tmux(
                socket,
                dir,
                &["list-clients", "-F", "#{client_pid}|#{client_name}"],
            )
            .1
        },
        |seen| seen.lines().any(|line| line.starts_with(&row)),
    );
    listed
        .lines()
        .find_map(|line| line.strip_prefix(&row))
        .unwrap_or_else(|| panic!("the client in {viewer}: {listed}"))
        .to_owned()
}

/// Record, from now on, every byte tmux draws on the nested client in
/// `viewer`'s pane. tmux writes a client's frames to its terminal itself, so
/// the record is what THAT client showed, in order, and a message that has
/// since expired is still in it.
fn record_client(socket: &Path, scratch: &Path, viewer: &str) -> PathBuf {
    let record = scratch.join(format!("{viewer}.terminal"));
    // Single-quoted for the shell tmux runs it with, so no base path breaks it.
    let quoted = record.display().to_string().replace('\'', r"'\''");
    let pipe = format!("cat >> '{quoted}'");
    assert!(
        tmux(socket, scratch, &["pipe-pane", "-o", "-t", viewer, &pipe]).0,
        "a recorder on {viewer}"
    );
    record
}

/// How many bytes `record` holds now: what a later wait reads past.
#[allow(
    clippy::disallowed_methods,
    reason = "a client's terminal record is read while the client still draws into it"
)]
fn recorded(record: &Path) -> usize {
    fs::read(record).map_or(0, |bytes| bytes.len())
}

/// Wait until `record` shows `needle` past byte `from`; the text past it.
#[allow(
    clippy::disallowed_methods,
    reason = "a client's terminal record is read while the client still draws into it"
)]
fn wait_drawn(record: &Path, from: usize, needle: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    let mut drawn = String::new();
    while Instant::now() < deadline {
        let bytes = fs::read(record).unwrap_or_default();
        drawn = String::from_utf8_lossy(bytes.get(from..).unwrap_or_default()).into_owned();
        if drawn.contains(needle) {
            return drawn;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let tail = drawn.get(drawn.floor_char_boundary(drawn.len().saturating_sub(600))..);
    panic!("the client never drew {needle:?}; it last drew {tail:?}");
}

fn click_status(socket: &Path, scratch: &Path, viewer: &str, client: &str, button: u8, x: usize) {
    std::thread::sleep(Duration::from_millis(600));
    let height_text = tmux(
        socket,
        scratch,
        &["display-message", "-p", "-c", client, "#{client_height}"],
    )
    .1;
    let height = height_text
        .trim()
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("client height: {height_text:?}"));
    mouse_event(socket, scratch, viewer, button, x, height, 'M');
    mouse_event(socket, scratch, viewer, button, x, height, 'm');
}

fn mouse_event(
    socket: &Path,
    scratch: &Path,
    viewer: &str,
    button: u8,
    x: usize,
    y: usize,
    suffix: char,
) {
    let event = format!("\u{1b}[<{button};{x};{y}{suffix}");
    assert!(
        tmux(socket, scratch, &["send-keys", "-t", viewer, "-l", &event],).0,
        "button {button}{suffix} on {viewer} at {x},{y}"
    );
}

/// This starts from the binding ae installed, feeds a real SGR mouse event to
/// the menu range, and observes the resulting menu on the exact client.
/// A second client watches the same pane: `$TMUX_PANE` alone cannot distinguish
/// them, which is the regression the explicit `--client` contract prevents.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one end-to-end two-client status mouse story"
)]
fn clicking_the_menu_range_opens_the_fleet_and_a_row_lands_on_the_lead() {
    let scratch = scratch("status-picker");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so a status-range click cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("custom-state");
    let project = scratch.join("project");
    let config = scratch.join("nondefault.config");
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            // A row lands on the lead only without a first-window chat: with
            // one, the session's focus hook sends the client on to it.
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n",
        )
        .is_ok()
    );
    for session in ["fleet-a", "fleet-b"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }

    // Put the real menu range at a deterministic coordinate while keeping
    // the launch-installed binding and the product's two-line status shape.
    let status_set = tmux(
        &socket,
        &scratch,
        &[
            "set-option",
            "-t",
            "fleet-a",
            "status-format[1]",
            "#[range=user|ae] ≡ #[norange]",
        ],
    );
    assert!(status_set.0, "set deterministic status");
    let clicked = nested_client(&socket, &scratch, "fleet-a", "clicked-viewer");
    let untouched = nested_client(&socket, &scratch, "fleet-a", "untouched-viewer");
    let clients = wait_for(
        "two clients on fleet-a's pane",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| {
            seen.lines()
                .filter(|line| line.contains("|fleet-a|"))
                .count()
                == 2
        },
    );
    let clicked_pane = clients
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{clicked}|fleet-a|")))
        .unwrap_or_else(|| panic!("clicked client: {clients}"));
    let clicked_pane = clicked_pane.to_owned();
    assert!(
        clients.contains(&format!("{untouched}|fleet-a|{clicked_pane}")),
        "both clients must watch the SAME pane: {clients}"
    );

    // Mouse-aware servers open on press and must survive the trailing release.
    // The 3.4 floor opens on release, after the event that would close its
    // keyboard-driven menu, and therefore must not also dispatch on press.
    std::thread::sleep(Duration::from_millis(600));
    let height_text = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &clicked, "#{client_height}"],
    )
    .1;
    let height = height_text
        .trim()
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("client height: {height_text:?}"));
    let menu_mouse = menu_mouse(&socket);
    mouse_event(&socket, &scratch, "clicked-viewer", 0, 2, height, 'M');
    let menu = if menu_mouse {
        let menu = wait_for(
            "the fleet menu from a real menu-button press",
            || {
                tmux(
                    &socket,
                    &scratch,
                    &["capture-pane", "-p", "-t", "clicked-viewer"],
                )
                .1
            },
            |seen| picker_is_open(seen) && seen.contains("fleet-b"),
        );
        mouse_event(&socket, &scratch, "clicked-viewer", 0, 2, height, 'm');
        menu
    } else {
        std::thread::sleep(Duration::from_millis(250));
        let held = tmux(
            &socket,
            &scratch,
            &["capture-pane", "-p", "-t", "clicked-viewer"],
        )
        .1;
        assert!(
            !picker_is_open(&held),
            "tmux 3.4 dispatched the picker before release: {held}"
        );
        mouse_event(&socket, &scratch, "clicked-viewer", 0, 2, height, 'm');
        wait_for(
            "the fleet menu from a real menu-button release",
            || {
                tmux(
                    &socket,
                    &scratch,
                    &["capture-pane", "-p", "-t", "clicked-viewer"],
                )
                .1
            },
            |seen| picker_is_open(seen) && seen.contains("fleet-b"),
        )
    };
    assert!(
        menu.contains("fleet-a") && menu.contains("fleet-b"),
        "{menu}"
    );
    std::thread::sleep(Duration::from_secs(1));
    let menu = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "clicked-viewer"],
    )
    .1;
    assert!(
        picker_is_open(&menu) && menu.contains("fleet-b"),
        "the menu closed after the status-button click: {menu}"
    );
    let other = tmux(
        &socket,
        &scratch,
        &["capture-pane", "-p", "-t", "untouched-viewer"],
    )
    .1;
    assert!(
        !picker_is_open(&other),
        "menu leaked to other client: {other}"
    );
    let fleet_b_main = tmux(
        &socket,
        &scratch,
        &[
            "show-options",
            "-v",
            "-t",
            "=fleet-b:",
            ae::theme::MAIN_PANE_OPTION,
        ],
    )
    .1
    .trim()
    .to_owned();
    assert!(fleet_b_main.starts_with('%'), "{fleet_b_main:?}");
    if menu_mouse {
        let (row_y, row_x) = menu
            .lines()
            .enumerate()
            .find_map(|(y, line)| line.find("fleet-b").map(|x| (y + 1, x + 1)))
            .unwrap_or_else(|| panic!("fleet-b row coordinates: {menu}"));
        // A real pointer moves onto the row before clicking it. In SGR mouse
        // mode, 35 is motion with no button held; tmux uses it to highlight
        // the choice that the following press selects.
        mouse_event(&socket, &scratch, "clicked-viewer", 35, row_x, row_y, 'M');
        mouse_event(&socket, &scratch, "clicked-viewer", 0, row_x, row_y, 'M');
        std::thread::sleep(Duration::from_millis(100));
        mouse_event(&socket, &scratch, "clicked-viewer", 0, row_x, row_y, 'm');
    } else {
        assert!(
            tmux(
                &socket,
                &scratch,
                &["send-keys", "-t", "clicked-viewer", "2"],
            )
            .0,
            "tmux 3.4 chooses the second row by its key"
        );
    }
    let landed = wait_for(
        "the fleet-b lead jump",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name}|#{client_session}|#{pane_id}",
                ],
            )
            .1
        },
        |seen| seen.contains(&format!("{clicked}|fleet-b|{fleet_b_main}")),
    );
    assert!(
        landed.contains(&format!("{untouched}|fleet-a|{clicked_pane}")),
        "the other same-pane client moved with the row: {landed}"
    );

    // Context-clicking the same range still opens the same picker.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["switch-client", "-c", &clicked, "-t", "=fleet-a"],
        )
        .0
    );
    wait_for(
        "the clicked client to return to fleet-a",
        || {
            tmux(
                &socket,
                &scratch,
                &["list-clients", "-F", "#{client_name}|#{client_session}"],
            )
            .1
        },
        |seen| seen.contains(&format!("{clicked}|fleet-a")),
    );
    click_status(&socket, &scratch, "clicked-viewer", &clicked, 2, 2);
    wait_for(
        "the fleet menu from a context click",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| picker_is_open(seen) && seen.contains("fleet-b"),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "clicked-viewer", "q"]
        )
        .0
    );
    wait_for(
        "the context-click fleet menu to close",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| !picker_is_open(seen),
    );

    // The same binding keeps the existing session-tab context menu. This is a
    // real session range click, not a direct display-menu invocation.
    let fleet_a_id = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-t", "fleet-a", "#{session_id}"],
    )
    .1;
    assert!(fleet_a_id.trim().starts_with('$'), "{fleet_a_id:?}");
    assert!(
        tmux(
            &socket,
            &scratch,
            &["split-window", "-d", "-h", "-t", "fleet-a:0"],
        )
        .0
    );
    let before_flip = tmux(
        &socket,
        &scratch,
        &[
            "list-panes",
            "-t",
            "fleet-a:0",
            "-F",
            "#{pane_id}|#{pane_left}",
        ],
    )
    .1;
    let clicked_left = before_flip
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{clicked_pane}|")))
        .unwrap_or_else(|| panic!("clicked pane before flip: {before_flip}"))
        .to_owned();
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "fleet-a",
                "status-format[1]",
                &format!("#[range=session|{}]fleet-a#[norange]", fleet_a_id.trim()),
            ],
        )
        .0
    );
    click_status(&socket, &scratch, "clicked-viewer", &clicked, 2, 2);
    wait_for(
        "the flip menu from a real session-range click",
        || {
            tmux(
                &socket,
                &scratch,
                &["capture-pane", "-p", "-t", "clicked-viewer"],
            )
            .1
        },
        |seen| seen.contains("Flip lead/colead panes"),
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &["send-keys", "-t", "clicked-viewer", "f"],
        )
        .0
    );
    wait_for(
        "the flip action to swap the clicked window",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "list-panes",
                    "-t",
                    "fleet-a:0",
                    "-F",
                    "#{pane_id}|#{pane_left}",
                ],
            )
            .1
        },
        |seen| {
            seen.lines()
                .find_map(|line| line.strip_prefix(&format!("{clicked_pane}|")))
                .is_some_and(|left| left != clicked_left)
        },
    );
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "fleet-a",
                "status-format[1]",
                "#[range=user|ae] ≡ #[norange]",
            ],
        )
        .0
    );

    // Once that client disappears, the public command refuses it instead of
    // letting tmux choose the other client still watching the same pane.
    assert!(tmux(&socket, &scratch, &["kill-session", "-t", "clicked-viewer"],).0);
    wait_for(
        "the clicked client to vanish",
        || tmux(&socket, &scratch, &["list-clients", "-F", "#{client_name}"]).1,
        |seen| !seen.lines().any(|line| line == clicked),
    );
    let refused = ae()
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX_TMPDIR", &scratch)
        .env("TMUX", format!("{},0,0", socket.display()))
        .env("TMUX_PANE", clicked_pane)
        .args(["orchestrator", "--popup", "--client", &clicked])
        .output()
        .expect("the picker invocation runs");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&clicked) && stderr.contains("vanished"),
        "{stderr}"
    );
}

const STATUS_MENU_ACTION: &str = "if-shell -F '##{&&:##{==:##{window_panes},2},##{==:##{window_zoomed_flag},0}}' 'swap-pane -d -s \"{top-left}\" -t \"{bottom-right}\"' 'display-message \"flip needs an unzoomed two-pane window\"'";

/// Two sessions and a real client viewing one, while the other supplies the
/// pane target for the menu.
fn stage_status_menu_target(socket: &Path, main: &Path) -> (String, String) {
    for words in [
        &["new-session", "-d", "-s", "clicked", "-x", "80", "-y", "24"][..],
        &["split-window", "-h", "-t", "clicked"][..],
        &["new-session", "-d", "-s", "viewed", "-x", "80", "-y", "24"][..],
        &["split-window", "-h", "-t", "viewed"][..],
    ] {
        assert!(tmux(socket, main, words).0, "setting up: {words:?}");
    }
    let attach = format!(
        "exec env -u TMUX tmux -u -S {} attach -t viewed",
        socket.display()
    );
    assert!(
        tmux(
            socket,
            main,
            &[
                "new-session",
                "-d",
                "-s",
                "viewer",
                "-x",
                "140",
                "-y",
                "40",
                &attach,
            ],
        )
        .0,
        "the nested client"
    );
    let client = wait_for(
        "a client on viewed",
        || {
            tmux(
                socket,
                main,
                &["list-clients", "-F", "#{client_name}|#{session_name}"],
            )
            .1
        },
        |seen| seen.lines().any(|line| line.ends_with("|viewed")),
    )
    .lines()
    .find_map(|line| line.strip_suffix("|viewed"))
    .unwrap_or_else(|| panic!("the viewed client has a name"))
    .to_owned();
    let clicked_pane = try_first_pane(
        |args| tmux(socket, main, args),
        &["-t", "clicked"],
        Instant::now() + SETUP_WAIT,
    )
    .unwrap_or_else(|why| panic!("the clicked session has a pane: {why}"));
    (client, clicked_pane)
}

fn pane_order(socket: &Path, main: &Path, session: &str) -> String {
    tmux(
        socket,
        main,
        &[
            "list-panes",
            "-t",
            session,
            "-F",
            "#{pane_index}|#{pane_id}|#{pane_left}",
        ],
    )
    .1
}

/// `display-menu -t <clicked pane>` supplies the target context to commands
/// chosen from the menu. This is the tmux-side half of the status binding pin:
/// the argv unit test fixes `<clicked pane>` as `{mouse}`, while this arm proves
/// the guarded action changes that window rather than the client's own window.
#[test]
fn a_status_menu_flip_targets_the_clicked_sessions_window() {
    let scratch = scratch("status-target");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!(
            "tmux is not runnable here, so the status menu's target context cannot be proven; \
             install tmux or run this suite where one exists"
        );
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let (client, clicked_pane) = stage_status_menu_target(&socket, &main);
    let clicked_before = pane_order(&socket, &main, "clicked");
    let viewed_before = pane_order(&socket, &main, "viewed");

    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            wait_for(
                "the flip menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |text| text.contains("Flip lead/colead panes"),
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "f"]).0);
        });
        assert!(
            tmux(
                &socket,
                &main,
                &[
                    "display-menu",
                    "-c",
                    &client,
                    "-t",
                    &clicked_pane,
                    "-T",
                    "#{session_name}",
                    "-x",
                    "C",
                    "-y",
                    "C",
                    "Flip lead/colead panes",
                    "f",
                    STATUS_MENU_ACTION,
                ],
            )
            .0,
            "tmux accepts the status menu action"
        );
        driver.join().expect("the key driver");
    });

    let clicked_after = pane_order(&socket, &main, "clicked");
    let viewed_after = pane_order(&socket, &main, "viewed");
    assert_ne!(
        clicked_after, clicked_before,
        "the clicked session flips: {clicked_before:?}"
    );
    assert_eq!(
        viewed_after, viewed_before,
        "the client's own session does not flip"
    );
}

/// The guard must be evaluated when the menu action runs, not when the menu is
/// drawn. Split the clicked window after the menu is visible, then choose the
/// row: a stale draw-time `2` would still swap panes instead of refusing.
#[test]
fn a_status_menu_flip_refuses_after_clicked_window_grows() {
    let scratch = scratch("status-guard");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!(
            "tmux is not runnable here, so the status menu guard cannot be proven; \
             install tmux or run this suite where one exists"
        );
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let main = scratch.join("main");
    let watcher = scratch.join("watcher");
    let (client, clicked_pane) = stage_status_menu_target(&socket, &main);

    std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            wait_for(
                "the flip menu",
                || tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1,
                |text| text.contains("Flip lead/colead panes"),
            );
            // Change the clicked window while display-menu is holding the client.
            assert!(tmux(&socket, &watcher, &["split-window", "-h", "-t", "clicked"]).0);
            let grown = wait_for(
                "the clicked window to grow",
                || pane_order(&socket, &watcher, "clicked"),
                |order| order.lines().count() == 3,
            );
            assert!(tmux(&socket, &watcher, &["send-keys", "-t", "viewer", "f"]).0);
            // The refusal is drawn when tmux gets to it, not on a schedule:
            // poll for it, and keep the last capture so a missing message
            // fails with what the client showed.
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut message = String::new();
            while Instant::now() < deadline {
                message = tmux(&socket, &watcher, &["capture-pane", "-p", "-t", "viewer"]).1;
                if message.contains("flip needs an unzoomed two-pane window") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            (grown, message)
        });
        assert!(
            tmux(
                &socket,
                &main,
                &[
                    "display-menu",
                    "-c",
                    &client,
                    "-t",
                    &clicked_pane,
                    "-T",
                    "#{session_name}",
                    "-x",
                    "C",
                    "-y",
                    "C",
                    "Flip lead/colead panes",
                    "f",
                    STATUS_MENU_ACTION,
                ],
            )
            .0,
            "tmux accepts the status menu action"
        );
        let (grown, message) = driver.join().expect("the key driver");
        let after = pane_order(&socket, &main, "clicked");
        assert!(
            after == grown && message.contains("flip needs an unzoomed two-pane window"),
            "guard must refuse without swapping; before={grown:?}, after={after:?}, message={message:?}"
        );
    });
}

/// Whether the session state a stop must PRESERVE is still on disk.
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture reading its own scratch directory; the capability boundary is about what PRODUCT code may reach"
)]
fn state_kept(dir: &Path) -> bool {
    fs::metadata(dir).is_ok()
}

/// The exact bytes of one session's metadata, for a byte-identical claim.
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture reading its own scratch directory; the capability boundary is about what PRODUCT code may reach"
)]
fn meta_bytes(dir: &Path) -> Vec<u8> {
    fs::read(dir.join("meta")).unwrap_or_default()
}

/// One file of a session, with the status a witness has to see.
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture reading its own scratch directory; the capability boundary is about what PRODUCT code may reach"
)]
fn scratch_text(dir: &Path, file: &str) -> std::io::Result<String> {
    fs::read_to_string(dir.join(file))
}

/// The events one session recorded, or nothing when it recorded none.
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture reading its own scratch directory; the capability boundary is about what PRODUCT code may reach"
)]
fn events_of(dir: &Path) -> String {
    fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default()
}

/// Wait until `session` is gone from `socket`, or give up and report.
fn session_gone(socket: &Path, scratch: &Path, session: &str) -> bool {
    for _ in 0..80 {
        let listed = tmux(socket, scratch, &["list-sessions", "-F", "#{session_name}"]).1;
        if !listed.lines().any(|line| line == session) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// The row the menu overlay drew `needle` on, counted from the top of the
/// captured client.
fn row_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} is not on the client: {text}"))
}

/// Open the clicked session's context menu from a real right-click and return
/// what the invoking client then shows.
fn open_context_menu(socket: &Path, scratch: &Path, viewer: &str, client: &str) -> String {
    let height_text = tmux(
        socket,
        scratch,
        &["display-message", "-p", "-c", client, "#{client_height}"],
    )
    .1;
    let height = height_text
        .trim()
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("client height: {height_text:?}"));
    let menu_mouse = menu_mouse(socket);
    mouse_event(socket, scratch, viewer, 2, 2, height, 'M');
    if !menu_mouse {
        std::thread::sleep(Duration::from_millis(250));
    }
    mouse_event(socket, scratch, viewer, 2, 2, height, 'm');
    wait_for(
        "the clicked session's context menu",
        || tmux(socket, scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Flip lead/colead panes") && seen.contains("Stop session"),
    )
}

/// The whole forward chain, from a real right-click to a stopped session.
///
/// Two ae sessions, and the client is attached to the one that is NOT clicked:
/// every step has to carry the clicked session, never the viewed one. Cancel
/// must leave both alive, and only the confirmed row may stop anything.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one end-to-end story: click, centred menu, confirm, cancel, confirm again, stop"
)]
fn a_right_click_offers_stop_and_only_a_confirmed_row_stops_the_clicked_session() {
    let scratch = scratch("session-menu-stop");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the session menu chain cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    for session in ["menu-clicked", "menu-viewed"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let listing = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}|#{session_id}"],
    )
    .1;
    let clicked_id = listing
        .lines()
        .find_map(|line| line.strip_prefix("menu-clicked|"))
        .unwrap_or_else(|| panic!("the clicked session is on the server: {listing}"))
        .to_owned();

    // A deterministic `session` range on the VIEWED session's status line,
    // naming the session that is NOT being viewed.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "menu-viewed",
                "status-format[1]",
                &format!("#[range=session|{clicked_id}] C #[norange]"),
            ],
        )
        .0,
        "set a deterministic session range"
    );
    // The viewed session gets a second pane: a centred menu must use the
    // client's whole terminal, not the pane the click landed in.
    assert!(tmux(&socket, &scratch, &["split-window", "-t", "menu-viewed"]).0);
    let viewer = "menu-viewer";
    let client = nested_client(&socket, &scratch, "menu-viewed", viewer);
    // A SECOND client on the same session. `$TMUX_PANE` cannot tell the two
    // apart, so only the explicit client carried through the chain can.
    let bystander = "menu-bystander";
    let _ = nested_client(&socket, &scratch, "menu-viewed", bystander);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        menu.contains("menu-clicked"),
        "the menu is titled with the CLICKED session: {menu}"
    );
    let height_text = tmux(
        &socket,
        &scratch,
        &["display-message", "-p", "-c", &client, "#{client_height}"],
    )
    .1;
    let height = height_text
        .trim()
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("client height: {height_text:?}"));
    let flip_row = row_of(&menu, "Flip lead/colead panes");
    assert!(
        flip_row > height / 5 && flip_row < height * 4 / 5,
        "the menu is centred on the client, not parked at the status line: row {flip_row} of {height}\n{menu}"
    );

    // The first row only ASKS. Cancel must leave both sessions alone.
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "s"]).0);
    let confirm = wait_for(
        "the confirmation menu",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Stop 'menu-clicked' now"),
    );
    assert!(
        confirm.contains("Stop session 'menu-clicked'?") && confirm.contains("Cancel"),
        "the confirmation names the exact session and offers cancel first: {confirm}"
    );
    let other = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", bystander]).1;
    assert!(
        !other.contains("Stop 'menu-clicked' now"),
        "the confirmation reached a client that did not ask for it: {other}"
    );
    let clicked_dir = root.join("sessions").join("menu-clicked");
    let before_meta = meta_bytes(&clicked_dir);
    let before_events = events_of(&clicked_dir);
    assert!(
        !before_meta.is_empty(),
        "the fixture has metadata to compare"
    );

    // CANCEL, then ESCAPE: dismissing the question and answering "no" must be
    // the same act, and neither may touch anything.
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "c"]).0);
    // A hold, left on purpose (#234): the confirmation's text leaves the
    // viewer's capture at once, yet a right-click sent right after that is not
    // taken (measured on tmux 3.6: 0 ms red, 300 ms green), and nothing shows
    // when the client takes clicks again.
    std::thread::sleep(Duration::from_secs(2));
    let dismissed = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(dismissed.contains("Stop session"), "{dismissed}");
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "s"]).0);
    wait_for(
        "the confirmation menu before Escape",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Stop 'menu-clicked' now"),
    );
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "Escape"]).0);
    // A hold before an absence, left on purpose (#234): a stop the Escape wrongly
    // chose would run as a `run-shell -b` job that nothing orders, so no
    // observation says that the window for it has passed.
    std::thread::sleep(Duration::from_secs(2));

    let listed = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}"],
    )
    .1;
    for session in ["menu-clicked", "menu-viewed"] {
        assert!(
            listed.lines().any(|line| line == session),
            "cancel or escape stopped {session}: {listed}"
        );
    }
    assert!(state_kept(&clicked_dir), "cancel removed session state");
    assert_eq!(
        meta_bytes(&clicked_dir),
        before_meta,
        "cancel and escape must leave the metadata byte for byte"
    );
    assert_eq!(
        events_of(&clicked_dir),
        before_events,
        "cancel and escape must write no event at all"
    );

    // The destructive row, and only it, hands the stop to the lifecycle owner.
    let reopened = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(reopened.contains("Stop session"), "{reopened}");
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "s"]).0);
    wait_for(
        "the confirmation menu again",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Stop 'menu-clicked' now"),
    );
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "S"]).0);
    assert!(
        session_gone(&socket, &scratch, "menu-clicked"),
        "the confirmed session is still running"
    );
    let listed = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}"],
    )
    .1;
    assert!(
        listed.lines().any(|line| line == "menu-viewed"),
        "the session the client was VIEWING must be untouched: {listed}"
    );
    let bystander_saw = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", bystander]).1;
    assert!(
        !bystander_saw.contains("Stopped menu-clicked"),
        "the outcome of one human's answer was broadcast to another client: {bystander_saw}"
    );
    assert!(
        state_kept(&root.join("sessions").join("menu-clicked")),
        "a stop preserves the session's state"
    );
    let events = events_of(&root.join("sessions").join("menu-clicked"));
    assert!(
        events.contains("stop confirmed by client"),
        "the human's confirmation is recorded with its provenance: {events}"
    );
}

/// The harder half of the same story: the client is attached to the session it
/// clicks. The `run-shell` job that answers lives on the server, so the stop
/// must still complete after the pane the human was looking at is gone — which
/// is exactly what the detached supervisor is for.
#[test]
fn confirming_the_session_you_are_viewing_still_completes_out_of_pane() {
    let scratch = scratch("session-menu-self");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the self-stop menu chain cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    // A second session so the fleet is not emptied by the one being stopped.
    for session in ["self-stopped", "self-other"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let listing = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}|#{session_id}"],
    )
    .1;
    let own_id = listing
        .lines()
        .find_map(|line| line.strip_prefix("self-stopped|"))
        .unwrap_or_else(|| panic!("the session is on the server: {listing}"))
        .to_owned();
    // The clicked range names the session the client is ALREADY viewing.
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "self-stopped",
                "status-format[1]",
                &format!("#[range=session|{own_id}] C #[norange]"),
            ],
        )
        .0
    );
    let viewer = "self-viewer";
    let client = nested_client(&socket, &scratch, "self-stopped", viewer);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(menu.contains("self-stopped"), "{menu}");
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "s"]).0);
    wait_for(
        "the confirmation for the session being viewed",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Stop 'self-stopped' now"),
    );
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "S"]).0);
    assert!(
        session_gone(&socket, &scratch, "self-stopped"),
        "a session confirmed from inside itself must still be stopped"
    );
    let listed = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}"],
    )
    .1;
    assert!(
        listed.lines().any(|line| line == "self-other"),
        "and only that one: {listed}"
    );
    assert!(
        state_kept(&root.join("sessions").join("self-stopped")),
        "a stop preserves the state of the session it was run from"
    );
    let events = events_of(&root.join("sessions").join("self-stopped"));
    assert!(
        events.contains("stop confirmed by client"),
        "the provenance survives the pane that asked: {events}"
    );
}

// ─── Slice 1: the delegated root, declared state, and the UUID correlation ───

/// The config every Slice 1 fixture launches with: one idle lead, no watchdog,
/// so the only state rows a menu can show are the ones the test declares.
fn write_state_fixture_config(project: &Path, config: &Path) {
    assert!(fs::create_dir_all(project).is_ok(), "the fixture project");
    assert!(
        fs::write(
            config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok(),
        "the fixture config"
    );
}

/// Read a fixture file the test itself planted.
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture reads back a state file it planted to prove what a click did"
)]
fn fixture_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// One declaration appended to a launched session's event container, in the
/// exact shape the `state` helper writes.
fn declare_state(dir: &Path, actor: &str, value: &str, reason: &str) {
    let ts = ae::time::Timestamp::now();
    let line = format!(
        "{{\"ts\":\"{ts}\",\"actor\":\"{actor}\",\"action\":\"state\",\"ref\":\"{value}\",\"summary\":\"{reason}\"}}\n"
    );
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .unwrap_or_else(|error| panic!("the declaration container opens: {error}"));
    std::io::Write::write_all(&mut file, line.as_bytes())
        .unwrap_or_else(|error| panic!("the declaration writes: {error}"));
}

/// A deterministic `session` status range on the VIEWED session's status line,
/// naming the CLICKED session's tmux id — the same shape the real status bar
/// gives a session-range click.
fn point_session_range_at(socket: &Path, scratch: &Path, viewed: &str, clicked_id: &str) {
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "set-option",
                "-t",
                viewed,
                "status-format[1]",
                &format!("#[range=session|{clicked_id}] C #[norange]"),
            ],
        )
        .0,
        "a deterministic session range on {viewed}"
    );
}

fn listing_id(socket: &Path, scratch: &Path, session: &str) -> String {
    let listing = tmux(
        socket,
        scratch,
        &["list-sessions", "-F", "#{session_name}|#{session_id}"],
    )
    .1;
    listing
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{session}|")))
        .unwrap_or_else(|| panic!("{session} is on the server: {listing}"))
        .to_owned()
}

/// The `_session-menu show` argv for one staged click, with an optional
/// wrong client pid so the clicker proof can be defeated on purpose.
fn show_argv(facts: &ShowFacts, view: Option<&str>) -> Vec<String> {
    let mut argv = [
        "_session-menu",
        "show",
        "--client",
        facts.client.as_str(),
        "--client-pid",
        facts.client_pid.as_str(),
        "--session",
        facts.session.as_str(),
        "--session-id",
        facts.session_id.as_str(),
        "--pane",
        facts.pane.as_str(),
        "--server-pid",
        facts.server_pid.as_str(),
        "--server-start",
        facts.server_start.as_str(),
    ]
    .into_iter()
    .map(ToOwned::to_owned)
    .collect::<Vec<_>>();
    if let Some(word) = view {
        argv.insert(2, word.to_owned());
    }
    argv
}

/// A hostile option value with a quote, a command separator and a sentinel.
fn hostile_option_value(sentinel: &Path) -> String {
    format!("bad'; touch {} ; '\"#", sentinel.display())
}

/// A right-click on a session whose events container is a directory: the root
/// must say the gap and keep both actions.
#[test]
fn a_right_click_with_an_unreadable_state_file_still_offers_both_actions() {
    let scratch = scratch("state-unreadable");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the state-gap menu cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-unread", "state-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_id = listing_id(&socket, &scratch, "state-unread");
    let container = root
        .join("sessions")
        .join("state-unread")
        .join("events.jsonl");
    let _ = fs::remove_file(&container);
    assert!(
        fs::create_dir_all(&container).is_ok(),
        "a directory in its place"
    );
    point_session_range_at(&socket, &scratch, "state-view", &clicked_id);
    let viewer = "state-viewer";
    let client = nested_client(&socket, &scratch, "state-view", viewer);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        menu.contains("state: unreadable (events: a directory)"),
        "an unreadable container is a named gap: {menu}"
    );
    assert!(
        !menu.contains("none declared"),
        "an unreadable container is never rendered as an empty one: {menu}"
    );
    assert!(menu.contains("Flip lead/colead panes"), "{menu}");
    assert!(menu.contains("Stop session"), "{menu}");
}

/// The same tmux session, a DIFFERENT state directory: no foreign declaration
/// may render, and the root says which correlation failed.
#[test]
fn a_right_click_on_a_same_name_replacement_shows_no_foreign_declarations() {
    let scratch = scratch("state-replaced");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the replacement menu cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-replaced", "state-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_id = listing_id(&socket, &scratch, "state-replaced");
    let clicked_dir = root.join("sessions").join("state-replaced");
    // The option still names incarnation A; the directory is swapped to B.
    let seeded = tmux(
        &socket,
        &scratch,
        &[
            "show-options",
            "-qv",
            "-t",
            "state-replaced",
            ae::theme::SESSION_ID_OPTION,
        ],
    )
    .1
    .trim()
    .to_owned();
    assert!(
        !seeded.is_empty(),
        "the launch seeded the UUID fact: {seeded:?}"
    );
    let meta = fixture_text(&clicked_dir.join("meta"));
    let replaced = meta.replace(
        &format!("session_id={seeded}"),
        "session_id=fa4a9b3e-0000-4000-8000-000000000000",
    );
    assert!(
        replaced.contains("fa4a9b3e"),
        "the fixture swapped the identity"
    );
    fs::write(clicked_dir.join("meta"), replaced)
        .unwrap_or_else(|error| panic!("the replacement meta writes: {error}"));
    declare_state(
        &clicked_dir,
        "lead",
        "blocked",
        "FOREIGN-DECLARATION-THAT-MUST-NOT-RENDER",
    );
    point_session_range_at(&socket, &scratch, "state-view", &clicked_id);
    let viewer = "state-viewer";
    let client = nested_client(&socket, &scratch, "state-view", viewer);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        !menu.contains("FOREIGN-DECLARATION"),
        "another incarnation's declaration rendered: {menu}"
    );
    assert!(
        menu.contains("state: unavailable (meta: identity mismatch)"),
        "the correlation gap is named: {menu}"
    );
    assert!(menu.contains("Flip lead/colead panes"), "{menu}");
    assert!(menu.contains("Stop session"), "{menu}");
}

/// A hostile `@ae_session_uuid` carries a quote, a separator and a sentinel:
/// it must reach no shell, and the root must refuse it safely.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the sentinel's absence on the filesystem is the boundary proof"
)]
fn a_hostile_session_uuid_option_never_reaches_a_shell_and_the_root_refuses_safely() {
    let scratch = scratch("state-hostile");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the hostile-option boundary cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-hostile", "state-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_id = listing_id(&socket, &scratch, "state-hostile");
    let sentinel = scratch.join("sentinel");
    let hostile = hostile_option_value(&sentinel);
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "state-hostile",
                ae::theme::SESSION_ID_OPTION,
                &hostile,
            ],
        )
        .0,
        "the hostile option is planted"
    );
    declare_state(
        &root.join("sessions").join("state-hostile"),
        "lead",
        "blocked",
        "HOSTILE-DECLARATION-THAT-MUST-NOT-RENDER",
    );
    point_session_range_at(&socket, &scratch, "state-view", &clicked_id);
    let viewer = "state-viewer";
    let client = nested_client(&socket, &scratch, "state-view", viewer);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        !sentinel.exists(),
        "the hostile option reached a shell and ran {:?}",
        sentinel.display()
    );
    assert!(
        !menu.contains("HOSTILE-DECLARATION"),
        "a hostile identity rendered declarations: {menu}"
    );
    assert!(
        menu.contains("state: unavailable (session identity invalid)"),
        "the hostile value is refused by name: {menu}"
    );
    assert!(menu.contains("Flip lead/colead panes"), "{menu}");
    assert!(menu.contains("Stop session"), "{menu}");
}

/// A clicker that was replaced between click and draw gets no draw and no
/// client message at all — only stderr — and the refusal must EXIT promptly:
/// the invocation is bounded, so a regression that lets the proof pass through
/// to a modal `display-menu` fails here instead of hanging the suite.
#[test]
fn an_unproven_replaced_clicker_gets_no_draw_and_no_client_message() {
    let scratch = scratch("state-clicker");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the clicker proof cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "clicker");
    let viewer = "clicker-viewer";
    let client = nested_client(&socket, &scratch, "clicker", viewer);
    std::thread::sleep(Duration::from_millis(600));
    let before = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1;

    let mut facts = gather_show_facts(&socket, &scratch, "clicker", &client);
    facts.client_pid = "1".to_owned();
    let child = show_child(&socket, &scratch, &root, &config, &facts, None);
    let output = reap_bounded(child, "the replaced-clicker show");
    assert_eq!(
        output.status.code(),
        Some(1),
        "a replaced clicker is a failure: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.stderr.is_empty(),
        "the refusal is reported on stderr"
    );
    std::thread::sleep(Duration::from_millis(400));
    let after = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1;
    assert_eq!(before, after, "an unproven clicker must draw nothing");
    assert!(
        !after.contains("Flip lead/colead panes"),
        "no menu reached the client: {after}"
    );
}

/// The whole detailed-state story from a real right-click: the invoking client
/// sees the clicked session's declared state with a clipped reason inside both
/// menu edges, no bystander sees anything, `s` reaches the existing
/// confirmation, and `f` still flips.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one end-to-end centred state menu story: draw, edges, bystander, both actions"
)]
fn a_right_click_shows_declared_state_and_keeps_flip_and_stop() {
    let scratch = scratch("state-detail");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the state menu cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-clicked", "state-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_id = listing_id(&socket, &scratch, "state-clicked");
    let reason = format!("CLIPPEDREASON-{}-TAIL", "x".repeat(200));
    declare_state(
        &root.join("sessions").join("state-clicked"),
        "lead",
        "blocked",
        &reason,
    );
    point_session_range_at(&socket, &scratch, "state-view", &clicked_id);
    // Both sessions get a second pane: the centred menu must use the client's
    // whole terminal, and the Flip row acts on the CAPTURED pane — the clicked
    // session's own.
    assert!(tmux(&socket, &scratch, &["split-window", "-t", "state-clicked"]).0);
    assert!(tmux(&socket, &scratch, &["split-window", "-t", "state-view"]).0);
    let clicked_before = pane_order(&socket, &scratch, "state-clicked");
    let viewed_before = pane_order(&socket, &scratch, "state-view");
    let viewer = "state-viewer";
    let client = nested_client(&socket, &scratch, "state-view", viewer);
    let bystander = "state-bystander";
    let _ = nested_client(&socket, &scratch, "state-view", bystander);
    std::thread::sleep(Duration::from_millis(600));

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        menu.contains("state-clicked"),
        "the title names the click: {menu}"
    );
    assert!(
        menu.contains("lead state: blocked — CLIPPEDREASON-") && menu.contains("..."),
        "the declared state renders with a clipped reason: {menu}"
    );
    assert!(
        !menu.contains(&reason),
        "the full reason is not on the menu: {menu}"
    );
    // Both edges, on the invoking client's own screen: the border line the
    // title sits in starts after column zero and ends inside the 140 columns.
    let title_row = row_of(&menu, "state-clicked");
    let title_line = menu.lines().nth(title_row).expect("the title line");
    let left: usize = title_line.chars().take_while(|c| *c == ' ').count();
    let right: usize = title_line.chars().count();
    assert!(left > 0, "the left menu edge is on screen: {title_line:?}");
    assert!(
        right < 140,
        "the right menu edge is on screen: {title_line:?}"
    );
    assert!(
        left.abs_diff(140 - right) <= 3,
        "the menu is centred on the client: left={left} right={right} {title_line:?}"
    );
    // The OTHER client on the same session sees nothing of it.
    let bystander_seen = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", bystander]).1;
    assert!(
        !bystander_seen.contains("Flip lead/colead panes")
            && !bystander_seen.contains("state: blocked"),
        "the menu reached a client that did not ask for it: {bystander_seen}"
    );

    // `s` still reaches the existing confirmation for the CLICKED session.
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "s"]).0);
    wait_for(
        "the confirmation menu",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Stop 'state-clicked' now"),
    );
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "c"]).0);
    // A hold, left on purpose (#234): see the Cancel hold in the stop-chain
    // test; the closed confirmation is visible before the client takes a click.
    std::thread::sleep(Duration::from_secs(2));

    // `f` still flips the captured pane's window — the CLICKED session's.
    let _ = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "f"]).0);
    let clicked_after = wait_for(
        "the flipped pane order",
        || pane_order(&socket, &scratch, "state-clicked"),
        |order| *order != clicked_before,
    );
    assert_ne!(clicked_after, clicked_before);
    assert_eq!(
        pane_order(&socket, &scratch, "state-view"),
        viewed_before,
        "the client's own session was never touched by the flip"
    );
}

/// One legacy RUNNING session for the upgrade backfill: a real tmux session and
/// a placeable meta that records its identity, its server and no UUID option.
fn stage_legacy_running_session(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    project: &Path,
    session: &str,
    uuid: &str,
) -> std::path::PathBuf {
    stage_legacy_running_session_with_pane(socket, scratch, root, project, session, uuid, None)
}

/// The same legacy record with an explicit `main_pane`: the wrong-membership
/// fixture records a pane that belongs to no live session.
#[allow(
    clippy::too_many_arguments,
    reason = "one legacy-session fixture tuple"
)]
fn stage_legacy_running_session_with_pane(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    project: &Path,
    session: &str,
    uuid: &str,
    main_pane: Option<&str>,
) -> std::path::PathBuf {
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "new-session",
                "-d",
                "-s",
                session,
                "-c",
                &project.display().to_string()
            ]
        )
        .0,
        "the legacy tmux session"
    );
    // A real legacy ae session carries the ownership pair; the sweep requires
    // it beside pane membership.
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "set-environment",
                "-t",
                session,
                ae::tmux::OWNERSHIP_VARIABLE,
                "1",
            ],
        )
        .0,
        "the legacy ownership marker"
    );
    assert!(
        tmux(
            socket,
            scratch,
            &[
                "set-environment",
                "-t",
                session,
                ae::tmux::HOME_VARIABLE,
                &root.display().to_string(),
            ],
        )
        .0,
        "the legacy state-root marker"
    );
    let pane = main_pane.map_or_else(
        || {
            try_first_pane(
                |args| tmux(socket, scratch, args),
                &["-t", session],
                Instant::now() + SETUP_WAIT,
            )
            .unwrap_or_else(|why| panic!("the legacy session has a pane: {why}"))
        },
        ToOwned::to_owned,
    );
    let dir = root.join("sessions").join(session);
    assert!(fs::create_dir_all(&dir).is_ok());
    let meta = format!(
        "{}={}\nmode=local\norigin={}\nsession={session}\nsession_id={uuid}\nwork_dir={}\nmain_pane={pane}\nwatchdog=false\ntmux_server={}\ntmux_server_kind=socket\n",
        ae::migrate::KEY,
        ae::migrate::CURRENT,
        project.display(),
        project.display(),
        socket.display(),
    );
    fs::write(dir.join("meta"), meta)
        .unwrap_or_else(|error| panic!("the legacy meta writes: {error}"));
    dir
}

/// Every session already running at release gains the UUID fact at upgrade, or
/// the installed fleet shows no detailed state until each session resumes.
#[test]
fn a_legacy_running_session_gains_the_uuid_option_at_upgrade() {
    let scratch = scratch("uuid-backfill");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the upgrade backfill cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok());
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    stage_legacy_running_session(&socket, &scratch, &root, &project, "legacy", uuid);
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    assert_eq!(
        ae::transport::observe_option_reading(&server, "legacy", ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "a legacy session carries no UUID fact yet"
    );
    let core = scratch.join("new-core");
    assert!(fs::write(&core, b"").is_ok(), "a core path for the repoint");
    ae::migrate::onto(&root, &core, "2026.9.77").expect("the sweep migrates the session");
    assert_eq!(
        ae::transport::observe_option_reading(&server, "legacy", ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Set(uuid.to_owned()),
        "the upgrade backfilled the fact from the meta"
    );
}

/// A pre-set nonempty value survives the sweep: the backfill is vacant-only.
#[test]
fn a_differing_nonempty_uuid_option_survives_the_upgrade_sweep() {
    let scratch = scratch("uuid-preserve");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the vacant-only sweep cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok());
    let meta_uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    let planted = "fa4a9b3e-0000-4000-8000-000000000000";
    stage_legacy_running_session(&socket, &scratch, &root, &project, "legacy", meta_uuid);
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "legacy",
                ae::theme::SESSION_ID_OPTION,
                planted,
            ],
        )
        .0,
        "the planted differing value"
    );
    let core = scratch.join("new-core");
    assert!(fs::write(&core, b"").is_ok());
    ae::migrate::onto(&root, &core, "2026.9.77").expect("the sweep migrates the session");
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    assert_eq!(
        ae::transport::observe_option_reading(&server, "legacy", ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Set(planted.to_owned()),
        "an unconditional set would have overwritten the planted value"
    );
}

/// A failed meta publication returns BEFORE any UUID write.
#[test]
fn a_failed_meta_publication_publishes_no_session_uuid() {
    let scratch = scratch("uuid-publish");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the publication ordering cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let name = "publication";
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", name]).0);
    let dir = scratch.join("state").join("sessions").join(name);
    assert!(
        fs::create_dir_all(dir.join("meta")).is_ok(),
        "a poisoned meta path"
    );
    let document = format!(
        "{}={}\nsession={name}\nsession_id=1b4e28ba-2fa1-11d2-883f-0016d3cc4321\n",
        ae::migrate::KEY,
        ae::migrate::CURRENT,
    );
    let live = live_proven_identity(&server, name);
    let result = ae::session_launch::publish_meta_and_seed_uuid(
        &server,
        Some(&live),
        &dir,
        false,
        &document,
    );
    assert!(
        result.is_err(),
        "a meta path that is a directory fails the publish"
    );
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "no option may exist after a failed publication"
    );
}

/// The identity stamped is the one in the document just published — never a
/// reread that a concurrent writer could have replaced.
#[test]
fn the_launch_uuid_comes_from_the_published_document_not_a_reread() {
    let scratch = scratch("uuid-document");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the document ordering cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let name = "document";
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", name]).0);
    let dir = scratch.join("state").join("sessions").join(name);
    assert!(fs::create_dir_all(&dir).is_ok());
    let stale = format!(
        "{}={}\nsession={name}\nsession_id=00000000-0000-4000-8000-000000000000\n",
        ae::migrate::KEY,
        ae::migrate::CURRENT,
    );
    fs::write(dir.join("meta"), &stale)
        .unwrap_or_else(|error| panic!("the stale meta writes: {error}"));
    let fresh = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    let document = format!(
        "{}={}\nsession={name}\nsession_id={fresh}\n",
        ae::migrate::KEY,
        ae::migrate::CURRENT,
    );
    let live = live_proven_identity(&server, name);
    let outcome =
        ae::session_launch::publish_meta_and_seed_uuid(&server, Some(&live), &dir, true, &document)
            .expect("a regular meta publishes over");
    assert_eq!(outcome, ae::session_launch::SeedOutcome::Recorded);
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Set(fresh.to_owned()),
        "a stale reread would have stamped the on-disk identity instead"
    );
    assert!(
        fixture_text(&dir.join("meta")).contains(fresh),
        "the publication itself happened"
    );
}

/// The one parser a FIFO would block: a state source observed non-regular is
/// refused before any open, and the read returns promptly.
#[test]
fn a_fifo_state_source_is_invalid_and_is_never_opened() {
    let scratch = scratch("state-fifo");
    let dir = scratch.join("session");
    assert!(fs::create_dir_all(&dir).is_ok());
    let store = ae::store::open(&dir);
    crate::cli::mkfifo(&store.events_path());
    let started = Instant::now();
    let read = store.events_source();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a FIFO must be classified without being opened"
    );
    assert!(
        matches!(read, ae::store::SourceRead::Invalid(ref reason) if reason.contains("fifo")),
        "a FIFO is an explicit invalid source: {read:?}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// A watchdog cycle over a session whose state directory was REPLACED must not
/// re-stamp the UUID fact, and the root it feeds must render the mismatch
/// instead of the foreign declaration.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one real watchdog cycle plus one real click proves no re-stamp and no foreign state"
)]
fn a_replaced_state_directory_cannot_re_stamp_the_uuid_fact() {
    let scratch = scratch("uuid-restamp");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the daemon re-stamp proof cannot run");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_watchdog_picker_config(&project, &config, &scratch);
    let session = "restamp";
    launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    let dir = root.join("sessions").join(session);
    let seeded = tmux(
        &socket,
        &scratch,
        &[
            "show-options",
            "-qv",
            "-t",
            session,
            ae::theme::SESSION_ID_OPTION,
        ],
    )
    .1
    .trim()
    .to_owned();
    assert!(!seeded.is_empty(), "the launch seeded the UUID fact");
    // The chat's first line follows its read of the meta it binds, so a later
    // replacement ends that chat and draws nothing of the new directory on the
    // screen this test reads.
    observe(
        |args| tmux(&socket, &scratch, args),
        &["capture-pane", "-p", "-t", &format!("={session}:0.0")],
        Instant::now() + PANE_WAIT,
        |screen| screen.contains(&format!("chat: {session} — lead pair")),
    );
    // The state directory is replaced by another incarnation's.
    let meta = fixture_text(&dir.join("meta"));
    fs::write(
        dir.join("meta"),
        meta.replace(
            &format!("session_id={seeded}"),
            "session_id=fa4a9b3e-0000-4000-8000-000000000000",
        ),
    )
    .unwrap_or_else(|error| panic!("the replacement meta writes: {error}"));
    declare_state(
        &dir,
        "lead",
        "blocked",
        "FOREIGN-FROM-THE-REPLACED-DIRECTORY",
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = ae::watchdog_lifecycle::run(
        &root,
        &[
            "start".to_owned(),
            session.to_owned(),
            "--".to_owned(),
            "--interval".to_owned(),
            "1".to_owned(),
            "--quiet-beat-ms".to_owned(),
            "10".to_owned(),
            "--tg-supervise-secs".to_owned(),
            "0".to_owned(),
        ],
        &mut out,
        &mut err,
    )
    .expect("watchdog start writes to buffers");
    assert_eq!(code, 0, "watchdog start: {}", String::from_utf8_lossy(&err));
    let fact = wait_for(
        "a completed watchdog cycle",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "show-options",
                    "-qv",
                    "-t",
                    session,
                    ae::theme::AGENTS_OPTION,
                ],
            )
            .1
        },
        |seen| !seen.trim().is_empty(),
    );
    assert!(
        !fact.trim().is_empty(),
        "the daemon published its roster fact"
    );
    out.clear();
    err.clear();
    let code = ae::watchdog_lifecycle::run(
        &root,
        &["stop".to_owned(), session.to_owned()],
        &mut out,
        &mut err,
    )
    .expect("watchdog stop writes to buffers");
    assert_eq!(code, 0, "watchdog stop: {}", String::from_utf8_lossy(&err));
    assert_eq!(
        tmux(
            &socket,
            &scratch,
            &[
                "show-options",
                "-qv",
                "-t",
                session,
                ae::theme::SESSION_ID_OPTION,
            ],
        )
        .1
        .trim(),
        seeded,
        "the watchdog must never re-stamp the UUID fact"
    );

    // The root the same click feeds renders the mismatch, not B's declaration.
    let own_id = listing_id(&socket, &scratch, session);
    point_session_range_at(&socket, &scratch, session, &own_id);
    let viewer = "restamp-viewer";
    let client = nested_client(&socket, &scratch, session, viewer);
    std::thread::sleep(Duration::from_millis(600));
    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        !menu.contains("FOREIGN-FROM-THE-REPLACED-DIRECTORY"),
        "the replacement's declaration rendered: {menu}"
    );
    assert!(
        menu.contains("state: unavailable (meta: identity mismatch)"),
        "the root floors on the mismatch: {menu}"
    );
    assert!(menu.contains("Flip lead/colead panes"), "{menu}");
    assert!(menu.contains("Stop session"), "{menu}");
}

/// The `needs-spike` measurement: one reverse scan over a 1.6 MB container
/// stays far inside the click-to-draw budget. The fixture is the size of the
/// largest live `events.jsonl` the recon measured (1,582,326 bytes).
#[test]
fn the_state_scan_on_a_1_6_mb_container_stays_within_the_click_to_draw_budget() {
    let scratch = scratch("state-latency");
    let dir = scratch.join("session");
    assert!(fs::create_dir_all(&dir).is_ok());
    let mut container = String::with_capacity(1_700_000);
    while container.len() < 1_582_326 {
        container.push_str(
            "{\"ts\":\"2026-09-13T08:00:00Z\",\"actor\":\"other\",\"action\":\"chat\",\"summary\":\"filler\"}\n",
        );
    }
    container.push_str(
        "{\"ts\":\"2026-09-13T09:00:00Z\",\"actor\":\"lead\",\"action\":\"state\",\"ref\":\"blocked\",\"summary\":\"the newest declaration\"}\n",
    );
    fs::write(dir.join("events.jsonl"), &container)
        .unwrap_or_else(|error| panic!("the latency container writes: {error}"));
    let bytes = container.clone().into_bytes();
    let actors = vec!["lead".to_owned()];
    let mut samples = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let found = ae::state::latest_for_all(&bytes, &actors);
        samples.push(started.elapsed());
        assert_eq!(found.len(), 1, "the scan finds the newest declaration");
    }
    samples.sort();
    let median = samples[samples.len() / 2];
    eprintln!(
        "state scan over {} bytes: median {median:?}, worst {:?}",
        bytes.len(),
        samples.last()
    );
    assert!(
        median < Duration::from_millis(150),
        "the scan exceeds the 150 ms click-to-draw budget: {median:?}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// The full identity a proof captures live: the server incarnation and the
/// session's id and creation.
fn live_proven_identity(server: &ServerId, name: &str) -> ae::session_launch::ProvenIdentity {
    let server_identity = ae::transport::observe_server_identity(server)
        .unwrap_or_else(|| panic!("the live server identity"));
    let session = ae::transport::observe_session_identity(server, name)
        .unwrap_or_else(|| panic!("the live session identity"));
    ae::session_launch::ProvenIdentity {
        server: server_identity,
        session,
    }
}

/// The facts one click captures, as the delegated `show` invocation reads them.
struct ShowFacts {
    client: String,
    client_pid: String,
    session: String,
    session_id: String,
    pane: String,
    server_pid: String,
    server_start: String,
}

/// Gather the facts from the live server for one staged session and client.
///
/// The client's pid comes from `list-clients`, matched by exact name, as
/// `dialog_identity` reads it and as the product's clicker proof does.
/// `display-message -t <client>` is NOT that read: `-t` is a target-pane, tmux
/// resolves a client name there to the client's SESSION and expands
/// `#{client_pid}` against the session's most recently active client — with a
/// second client attached, whichever attached last — so the named client would
/// be paired with another attachment's pid and the proof would refuse it. The
/// session facts stay on the CLICKED session: a click on the fleet strip names
/// a session the clicker need not be attached to.
fn gather_show_facts(socket: &Path, scratch: &Path, session: &str, client: &str) -> ShowFacts {
    let read = |format: &str, target: Option<&str>| {
        let mut words = vec!["display-message".to_owned(), "-p".to_owned()];
        if let Some(target) = target {
            words.push("-t".to_owned());
            words.push(target.to_owned());
        }
        words.push(format.to_owned());
        tmux(
            socket,
            scratch,
            &words.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .1
        .trim()
        .to_owned()
    };
    let listed = tmux(
        socket,
        scratch,
        &["list-clients", "-F", "#{client_name}|#{client_pid}"],
    )
    .1;
    let client_pid = listed
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{client}|")))
        .unwrap_or_else(|| panic!("client {client} answers its pid: {listed:?}"));
    ShowFacts {
        client: client.to_owned(),
        client_pid: client_pid.to_owned(),
        session: session.to_owned(),
        session_id: read("#{session_id}", Some(session)),
        pane: read("#{pane_id}", Some(session)),
        server_pid: read("#{pid}", None),
        server_start: read("#{start_time}", None),
    }
}

/// Start one `_session-menu show` invocation as a bounded child.
fn show_child(
    socket: &Path,
    scratch: &Path,
    root: &Path,
    config: &Path,
    facts: &ShowFacts,
    view: Option<&str>,
) -> OwnedChild {
    let mut command = ae();
    command
        .env("HOME", scratch)
        .env("AE_HOME", root)
        .env("CONFIG_FILE", config)
        .env("TMUX_TMPDIR", scratch)
        .env("TMUX", format!("{},0,0", socket.display()))
        .env_remove("TMUX_PANE")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .args(show_argv(facts, view));
    command
        .spawn()
        .unwrap_or_else(|error| panic!("the show invocation starts: {error}"))
}

/// Wait for the child to exit, and refuse to wait forever: a refused click
/// must exit promptly, and a drawn menu is dismissed by the caller first.
fn reap_bounded(mut child: OwnedChild, what: &str) -> std::process::Output {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .unwrap_or_else(|error| panic!("{what} reaps: {error}"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => panic!("{what} try_wait: {error}"),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("{what} did not exit within {PATIENCE:?}");
}

/// The upgrade backfill is MEMBERSHIP-PROVEN: a state directory whose recorded
/// main pane is not part of the same-name live session must stay vacant —
/// otherwise a stale identity would be pinned to an unrelated incarnation, and
/// its declarations would render on that session's root.
#[test]
fn the_upgrade_backfill_refuses_a_session_that_does_not_own_the_state_directory() {
    let scratch = scratch("uuid-membership");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the membership gate cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok());
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    stage_legacy_running_session_with_pane(
        &socket,
        &scratch,
        &root,
        &project,
        "legacy",
        uuid,
        Some("%999"),
    );
    let core = scratch.join("new-core");
    assert!(fs::write(&core, b"").is_ok());
    ae::migrate::onto(&root, &core, "2026.9.77").expect("the sweep migrates the session");
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    assert_eq!(
        ae::transport::observe_option_reading(&server, "legacy", ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "a state directory this live session does not own must not be stamped onto it"
    );
}

/// A non-regular `meta` is classified BEFORE any open: a FIFO must not block
/// the draw, a symlink must not be followed, a directory is a named gap — and
/// the action floor is drawn in every case.
#[test]
fn a_nonregular_meta_still_draws_the_floor_and_never_blocks() {
    let scratch = scratch("meta-nonregular");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the meta classification cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, "meta-bad");
    let meta = root.join("sessions").join("meta-bad").join("meta");
    let elsewhere = scratch.join("elsewhere-meta");
    assert!(fs::write(&elsewhere, "session_id=x\n").is_ok());

    for (label, shape, expected) in [
        ("fifo", "fifo", "state: unavailable (meta: a fifo)"),
        ("symlink", "symlink", "state: unavailable (meta: a symlink)"),
        (
            "directory",
            "directory",
            "state: unavailable (meta: a directory)",
        ),
    ] {
        let _ = fs::remove_file(&meta);
        let _ = fs::remove_dir_all(&meta);
        match shape {
            "fifo" => crate::cli::mkfifo(&meta),
            "symlink" => std::os::unix::fs::symlink(&elsewhere, &meta).unwrap(),
            _ => {
                assert!(fs::create_dir_all(&meta).is_ok());
            }
        }
        let viewer = format!("meta-{label}-viewer");
        let client = nested_client(&socket, &scratch, "meta-bad", &viewer);
        std::thread::sleep(Duration::from_millis(400));
        let facts = gather_show_facts(&socket, &scratch, "meta-bad", &client);
        let child = show_child(&socket, &scratch, &root, &config, &facts, None);
        let drawn = wait_for(
            &format!("the {label} meta gap root"),
            || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", &viewer]).1,
            |seen| seen.contains("Flip lead/colead panes") && seen.contains("Stop session"),
        );
        assert!(
            drawn.contains(expected),
            "{label}: the gap names the observed shape: {drawn}"
        );
        assert!(
            !drawn.contains("none declared"),
            "{label}: a refused node is never rendered as an empty one: {drawn}"
        );
        assert!(tmux(&socket, &scratch, &["send-keys", "-t", &viewer, "Escape"]).0);
        let output = reap_bounded(child, &format!("the {label} show"));
        assert_eq!(
            output.status.code(),
            Some(0),
            "{label}: stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(tmux(&socket, &scratch, &["detach-client", "-t", &client]).0);
    }
}

/// The ladder is chosen from the FINAL live dimensions, not a build-time
/// snapshot: the same click on a client resized SMALL draws the degraded root
/// with both actions and only one declaration row.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one resize-then-click story proves the live-dimension ladder end to end"
)]
fn a_resized_client_gets_the_live_degraded_root_not_a_build_dimension_one() {
    let scratch = scratch("state-resize");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the live-dimension ladder cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-resize", "state-resize-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_dir = root.join("sessions").join("state-resize");
    // Three roster actors with three declarations: the full root is taller
    // than the resized client, so a build-dimension fit would draw all three.
    let meta = fixture_text(&clicked_dir.join("meta"));
    fs::write(
        clicked_dir.join("meta"),
        format!("{meta}seat.builder=builder\nseat.colead=colead\n"),
    )
    .unwrap_or_else(|error| panic!("the extra roster writes: {error}"));
    declare_state(&clicked_dir, "lead", "working", "FIRST-ACTOR-REASON");
    declare_state(&clicked_dir, "builder", "blocked", "SECOND-ACTOR-REASON");
    declare_state(&clicked_dir, "colead", "waiting-user", "THIRD-ACTOR-REASON");
    let clicked_id = listing_id(&socket, &scratch, "state-resize");
    point_session_range_at(&socket, &scratch, "state-resize-view", &clicked_id);
    let viewer = "state-resize-viewer";
    let client = nested_client(&socket, &scratch, "state-resize-view", viewer);
    std::thread::sleep(Duration::from_millis(600));
    // Resize BEFORE the click; the inner attach propagates the new terminal.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["resize-window", "-t", viewer, "-x", "60", "-y", "10"]
        )
        .0
    );
    wait_for(
        "the resized client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &client,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "60x10",
    );

    let menu = open_context_menu(&socket, &scratch, viewer, &client);
    assert!(
        menu.contains("lead state: working — FIRST-ACTOR-REASON"),
        "the newest first-actor state is the one status row: {menu}"
    );
    assert!(
        !menu.contains("SECOND-ACTOR-REASON") && !menu.contains("THIRD-ACTOR-REASON"),
        "a build-dimension fit would have drawn the full menu: {menu}"
    );
    let state_rows = menu
        .lines()
        .filter(|line| line.contains(" state: "))
        .count();
    assert_eq!(state_rows, 1, "status-only keeps exactly one row: {menu}");
    assert!(menu.contains("Flip lead/colead panes"), "{menu}");
    assert!(menu.contains("Stop session"), "{menu}");
    assert!(
        menu.contains("End session"),
        "the degraded root keeps End beside Stop: {menu}"
    );
}

/// The UUID write carries the FULL immutable identity and reproves it: a
/// same-name replacement behind a REPLACED SERVER inside the same second —
/// where the reclaimed `$0` and the whole-second `#{session_created}` both
/// collide — can never receive the proven incarnation's UUID, by the writer or
/// through the publish helper.
#[test]
fn a_same_name_replacement_after_the_proof_stays_vacant() {
    let scratch = scratch("uuid-replacement");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the replacement reproof cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let name = "swap";
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    // The collision fixture: create the session, replace the whole SERVER on
    // the same socket, and recreate the name — retrying the pair until the id
    // AND the creation second collide, with NO sleep in the production window.
    // Bounded: a slow host fails loud instead of restarting servers forever.
    let (proven, replacement) = {
        const ATTEMPTS: usize = 60;
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut found = None;
        for _ in 0..ATTEMPTS {
            if Instant::now() >= deadline {
                break;
            }
            replace_server(&socket, &scratch, name);
            let first = live_proven_identity(&server, name);
            replace_server(&socket, &scratch, name);
            let second = live_proven_identity(&server, name);
            if first.session.id == second.session.id
                && first.session.created == second.session.created
            {
                found = Some((first, second));
                break;
            }
        }
        found.unwrap_or_else(|| {
            panic!("the collision fixture never collided within {ATTEMPTS} attempts / 30s")
        })
    };
    assert_eq!(
        proven.session.id, replacement.session.id,
        "the fixture really reclaimed the id"
    );
    assert_eq!(
        proven.session.created, replacement.session.created,
        "the fixture really collided inside one creation second"
    );
    assert_ne!(
        proven.server, replacement.server,
        "the fixture really replaced the server"
    );

    assert_eq!(
        ae::session_launch::seed_session_uuid(&server, &proven, uuid),
        ae::session_launch::SeedOutcome::Vacant,
        "the writer must refuse a replacement the server pair disproves"
    );
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "the replacement stays vacant after the direct writer"
    );

    // The same through the publish helper: the meta publishes, the seed refuses.
    let dir = scratch.join("state").join("sessions").join(name);
    assert!(fs::create_dir_all(&dir).is_ok());
    let document = format!(
        "{}={}\nsession={name}\nsession_id={uuid}\n",
        ae::migrate::KEY,
        ae::migrate::CURRENT,
    );
    assert_eq!(
        ae::session_launch::publish_meta_and_seed_uuid(
            &server,
            Some(&proven),
            &dir,
            false,
            &document
        )
        .expect("the meta publishes"),
        ae::session_launch::SeedOutcome::Vacant
    );
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "the replacement stays vacant through the helper too"
    );
}

/// A `tmux` shim that logs every call and blocks ONE call it recognizes — the
/// `#{version}` probe at the end of the source reads — until the test releases
/// it. It then execs the real tmux from the PATH handed in.
fn write_tmux_shim(dir: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    assert!(fs::create_dir_all(dir).is_ok());
    let shim = dir.join("tmux");
    let script = "#!/bin/sh\n\
        printf '%s\\n' \"$*\" >> \"$AE_SHIM_LOG\"\n\
        case \"$*\" in\n\
        \x20 *'#{version}'*)\n\
        \x20   : > \"$AE_SHIM_BLOCKED\"\n\
        \x20   while [ ! -e \"$AE_SHIM_RELEASE\" ]; do sleep 0.05; done\n\
        \x20   ;;\n\
        esac\n\
        PATH=\"$AE_SHIM_REAL_PATH\" exec tmux \"$@\"\n";
    assert!(fs::write(&shim, script).is_ok(), "the tmux shim writes");
    assert!(
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).is_ok(),
        "the tmux shim is executable"
    );
    crate::warm::script(&shim);
}

/// The ordering contract the reviewer asked to pin: the source reads finish
/// FIRST, and the ONE final proof runs immediately before the fit/draw. The
/// shim blocks the version probe — the last read — so the test can resize the
/// client in that window; on these bytes the proof then reads the NEW
/// dimensions and the root degrades. If the proof ran before the reads, the
/// old dimensions would be frozen and the full menu would be drawn.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the shim PATH is read from the test's own environment to hand the real tmux to the shim"
)]
#[allow(
    clippy::too_many_lines,
    reason = "one gated ordering story: stage, block the last read, resize, release, prove the draw"
)]
fn a_resize_between_the_reads_and_the_final_proof_degrades_the_root() {
    let scratch = scratch("state-order");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the proof ordering cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    for session in ["state-order", "state-order-view"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    let clicked_dir = root.join("sessions").join("state-order");
    let meta = fixture_text(&clicked_dir.join("meta"));
    fs::write(
        clicked_dir.join("meta"),
        format!("{meta}seat.builder=builder\nseat.colead=colead\n"),
    )
    .unwrap_or_else(|error| panic!("the extra roster writes: {error}"));
    declare_state(&clicked_dir, "lead", "working", "FIRST-ORDER-REASON");
    declare_state(&clicked_dir, "builder", "blocked", "SECOND-ORDER-REASON");
    declare_state(&clicked_dir, "colead", "waiting-user", "THIRD-ORDER-REASON");
    let clicked_id = listing_id(&socket, &scratch, "state-order");
    point_session_range_at(&socket, &scratch, "state-order-view", &clicked_id);
    let viewer = "state-order-viewer";
    let client = nested_client(&socket, &scratch, "state-order-view", viewer);
    std::thread::sleep(Duration::from_millis(600));

    let shim = scratch.join("shim");
    write_tmux_shim(&shim);
    let log = scratch.join("shim.log");
    let blocked = scratch.join("shim.blocked");
    let release = scratch.join("shim.release");
    let real_path = std::env::var("PATH").expect("the test PATH");
    let mut facts = gather_show_facts(&socket, &scratch, "state-order", &client);
    facts.client_pid = facts.client_pid.clone();
    let mut command = ae();
    command
        .env("HOME", &scratch)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", &config)
        .env("TMUX_TMPDIR", &scratch)
        .env("TMUX", format!("{},0,0", socket.display()))
        .env_remove("TMUX_PANE")
        .env("PATH", format!("{}:{real_path}", shim.display()))
        .env("AE_SHIM_LOG", &log)
        .env("AE_SHIM_BLOCKED", &blocked)
        .env("AE_SHIM_RELEASE", &release)
        .env("AE_SHIM_REAL_PATH", &real_path)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .args(show_argv(&facts, None));
    let mut child = command
        .spawn()
        .unwrap_or_else(|error| panic!("the shimmed show starts: {error}"));
    wait_for(
        "the version probe to block after the reads",
        || {
            fs::read_to_string(&log).unwrap_or_default()
                + if blocked.exists() { "blocked" } else { "" }
        },
        |seen| seen.contains("blocked"),
    );
    // RESIZE AFTER THE READS, BEFORE THE FINAL PROOF.
    assert!(
        tmux(
            &socket,
            &scratch,
            &["resize-window", "-t", viewer, "-x", "60", "-y", "10"]
        )
        .0
    );
    wait_for(
        "the resized client",
        || {
            tmux(
                &socket,
                &scratch,
                &[
                    "display-message",
                    "-p",
                    "-c",
                    &client,
                    "#{client_width}x#{client_height}",
                ],
            )
            .1
        },
        |seen| seen.trim() == "60x10",
    );
    assert!(fs::write(&release, b"go").is_ok(), "release the shim");
    let menu = wait_for(
        "the ordered root",
        || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
        |seen| seen.contains("Flip lead/colead panes") && seen.contains("Stop session"),
    );
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        menu.contains("lead state: working — FIRST-ORDER-REASON"),
        "the final proof's live dimensions give the status-only root: {menu}"
    );
    assert!(
        !menu.contains("SECOND-ORDER-REASON") && !menu.contains("THIRD-ORDER-REASON"),
        "a proof taken BEFORE the reads would freeze the old 140x40 fit and draw the full menu: {menu}"
    );
    let state_rows = menu
        .lines()
        .filter(|line| line.contains(" state: "))
        .count();
    assert_eq!(state_rows, 1, "status-only keeps exactly one row: {menu}");
}

#[allow(
    clippy::disallowed_methods,
    reason = "the direct terminal record must be repeatedly read before its client detaches"
)]
fn wait_for_direct_menu_geometry(
    record: &Path,
    needle: &str,
) -> Result<(MenuGeometry, Vec<u8>), Vec<u8>> {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        last = fs::read(record).unwrap_or_default();
        if let Some(geometry) = direct_menu_geometry(&last, needle) {
            return Ok((geometry, last));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // The caller reports: it holds the `show` child whose stderr says whether
    // the draw was refused, and a record without the menu cannot say that.
    Err(last)
}

/// The direct terminal record once the `title` dialog is drawn: its titled top
/// edge and its `Close` row. tmux writes a dialog row by row with `Close` last,
/// so the top edge alone is no picture of it. The bottom edge is no witness:
/// the Activity dialog's record ends at `Close`.
#[allow(
    clippy::disallowed_methods,
    reason = "the direct terminal record must be repeatedly read before its client detaches"
)]
fn wait_for_drawn_dialog(record: &Path, title: &str) -> Option<Vec<u8>> {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        let seen = fs::read(record).unwrap_or_default();
        if direct_menu_geometry(&seen, title).is_some()
            && String::from_utf8_lossy(&seen).contains("Close")
        {
            return Some(seen);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// The direct terminal-byte oracle for the delegated draw: `show` is invoked
/// as the binding invokes it (not through a mouse event), and the invoking
/// client's own ANSI record shows the declared state inside BOTH menu edges
/// while a second direct client on the same session receives nothing. The
/// REAL right-click chain — mouse event, `s`, confirm, `S` — is covered by
/// `a_right_click_offers_stop_and_only_a_confirmed_row_stops_the_clicked_session`;
/// together they compose click-to-draw coverage.
#[test]
#[allow(clippy::disallowed_methods)]
#[allow(
    clippy::too_many_lines,
    reason = "one direct-byte story on two real clients: draw, edges, content, bystander silence"
)]
fn the_delegated_root_draws_declared_state_on_direct_terminal_bytes() {
    let scratch = scratch("state-direct");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the direct-byte proof cannot run");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    // The chat pane reaches every client and prints this declaration itself, so
    // DIRECTBYTES on the bystander's record names the menu only without a chat.
    let without_chat = format!("{}chat = off\n", fixture_text(&config));
    assert!(
        fs::write(&config, without_chat).is_ok(),
        "the chat-off config"
    );
    let session = "state-direct";
    launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    let own_id = listing_id(&socket, &scratch, session);
    point_session_range_at(&socket, &scratch, session, &own_id);
    let reason = format!("DIRECTBYTES-{}-TAIL", "y".repeat(200));
    declare_state(
        &root.join("sessions").join(session),
        "lead",
        "blocked",
        &reason,
    );

    let viewed = scratch.join("direct-viewed.terminal");
    let ignored = scratch.join("direct-bystander.terminal");
    let (client, mut viewed_terminal) =
        direct_terminal_client(&socket, &scratch, &root, &config, session, 120, 30, &viewed);
    let (bystander, mut ignored_terminal) = direct_terminal_client(
        &socket, &scratch, &root, &config, session, 120, 30, &ignored,
    );

    let facts = gather_show_facts(&socket, &scratch, session, &client);
    let child = show_child(&socket, &scratch, &root, &config, &facts, None);
    let (geometry, raw) = match wait_for_direct_menu_geometry(&viewed, session) {
        Ok(found) => found,
        Err(last) => {
            // Say what the product said. A refused draw is one line on the
            // show child's stderr and nothing on the client; without it, a
            // record with no menu reads as a slow draw when none was asked for.
            let mut child = child;
            let _ = child.kill();
            let (status, stderr) = match child.wait_with_output() {
                Ok(output) => (
                    output.status.to_string(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ),
                Err(error) => (format!("unreaped ({error})"), String::new()),
            };
            let tail_start = last.len().saturating_sub(600);
            let tail = String::from_utf8_lossy(&last[tail_start..]);
            panic!(
                "direct session-menu title never settled; show {status}, stderr={stderr:?}; \
                 terminal tail={tail:?}"
            );
        }
    };
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("lead state: blocked — DIRECTBYTES-") && text.contains("..."),
        "the invoking client's own bytes carry the clipped declaration"
    );
    assert!(
        !text.contains(&reason),
        "the full reason is not on the terminal"
    );
    assert!(text.contains("Flip lead/colead panes") && text.contains("Stop session"));
    // Both edges: the title row starts after column zero and ends inside the
    // 120-column client, and its middle is the client's middle.
    let columns = geometry.right.saturating_sub(geometry.left) + 1;
    let middle = geometry.left + columns / 2;
    assert!(geometry.left > 0, "left edge on screen: {geometry:?}");
    assert!(
        geometry.right < 119,
        "right edge inside the client: {geometry:?}"
    );
    assert!(
        middle.abs_diff(120 / 2) <= 1,
        "menu centred on the direct client: {geometry:?}"
    );
    // The bystander's own terminal bytes stay silent — proven on bytes that
    // exist: its attach redraw is on its record (an empty record would make
    // "received no menu" true of a client that received nothing at all), and
    // the menu is not.
    std::thread::sleep(Duration::from_millis(400));
    let other_raw = fs::read(&ignored).unwrap_or_default();
    assert!(
        !other_raw.is_empty(),
        "the bystander's attach redraw reaches its own record"
    );
    let other_text = String::from_utf8_lossy(&other_raw);
    assert!(
        !other_text.contains("Flip lead/colead panes")
            && !other_text.contains("DIRECTBYTES-")
            && direct_menu_geometry(&other_raw, session).is_none(),
        "a client that did not ask received the menu"
    );
    let _ = tmux(&socket, &scratch, &["detach-client", "-t", &client]);
    let _ = tmux(&socket, &scratch, &["detach-client", "-t", &bystander]);
    // BOUNDED teardown: the draw may still hold the clients, so nothing here
    // waits on a process that could outlive the test's patience.
    let mut child = child;
    let _ = child.kill();
    let _ = child.wait();
    for terminal in [&mut viewed_terminal, &mut ignored_terminal] {
        let _ = terminal.kill();
        let _ = terminal.wait();
    }
}

/// The MIGRATE-side pane capture describes the pane's own session while it
/// lives; after a same-name replacement (even with reused pane and session ids)
/// its server pair differs, and the guarded write refuses the stale proof. The
/// LAUNCH no longer captures this way at all — its identity comes from the
/// creating command (see `the_launch_identity_comes_from_the_creating_new_session_command`).
#[test]
fn a_pane_capture_describes_the_panes_own_session() {
    let scratch = scratch("uuid-pane-capture");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the pane-bound capture cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let name = "captured";
    let pane = tmux(
        &socket,
        &scratch,
        &["new-session", "-d", "-s", name, "-P", "-F", "#{pane_id}"],
    )
    .1
    .trim()
    .to_owned();
    let proven =
        ae::session_launch::pane_proven_identity(&server, &pane).expect("the pane identity");
    // The capture through the LIVE pane is exactly the live session's identity.
    assert_eq!(
        &proven.session,
        &ae::transport::observe_session_identity(&server, name).expect("the named identity"),
        "a live pane captures its own session, not a name lookup"
    );
    // Replace the whole server: ids and pane numbers may collide again, but the
    // server pair cannot.
    replace_server(&socket, &scratch, name);
    if let Some(reused) = ae::session_launch::pane_proven_identity(&server, &pane) {
        assert_ne!(
            reused.server, proven.server,
            "a replacement cannot share the proven server incarnation"
        );
    }
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    assert_eq!(
        ae::session_launch::seed_session_uuid(&server, &proven, uuid),
        ae::session_launch::SeedOutcome::Vacant,
        "a stale pane identity cannot seed a replacement"
    );
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "the replacement stays vacant"
    );
}

/// A legacy record whose session was replaced across a SERVER RESTART — same
/// name, reused recorded main pane, no ownership pair — must stay VACANT:
/// pane membership alone cannot tell the replacement from the proven session.
#[test]
fn a_legacy_session_replaced_across_a_server_restart_stays_vacant() {
    let scratch = scratch("uuid-legacy-restart");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the legacy restart proof cannot run");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    assert!(fs::create_dir_all(&project).is_ok());
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    let dir = stage_legacy_running_session_with_pane(
        &socket, &scratch, &root, &project, "legacy", uuid, None,
    );
    // Replace the whole server and recreate the name with raw tmux: no
    // ownership pair, and the recorded main pane is made to match the new
    // session's pane, exactly the collision membership alone cannot see.
    replace_server(&socket, &scratch, "legacy");
    let reused_pane = try_first_pane(
        |args| tmux(&socket, &scratch, args),
        &["-t", "legacy"],
        Instant::now() + SETUP_WAIT,
    )
    .unwrap_or_else(|why| panic!("the replacement has a pane: {why}"));
    let meta = fixture_text(&dir.join("meta"));
    fs::write(
        dir.join("meta"),
        meta.replace("main_pane=%999", "main_pane=%0"),
    )
    .unwrap_or_else(|error| panic!("the recorded pane rewrites: {error}"));
    assert_eq!(reused_pane, "%0", "the fixture really reuses the pane id");
    let core = scratch.join("new-core");
    assert!(fs::write(&core, b"").is_ok());
    ae::migrate::onto(&root, &core, "2026.9.77").expect("the sweep runs");
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    assert_eq!(
        ae::transport::observe_option_reading(&server, "legacy", ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "a replacement without the ownership pair must not receive the legacy UUID"
    );
}

/// The launch's identity comes out of the creating `new-session -P` command
/// itself. A capture taken LATER through the reusable pane can describe a
/// replacement after a server restart; the creating command's identity cannot,
/// and the guarded write refuses the stale one.
#[test]
fn the_launch_identity_comes_from_the_creating_new_session_command() {
    let scratch = scratch("uuid-create-identity");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the create-command identity cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let work = scratch.join("project");
    assert!(fs::create_dir_all(&work).is_ok());
    let name = "created";
    // Keep the first failure and all three diagnostics, as replace_server
    // does. A fresh socket has no previous server whose shutdown can race.
    let args = [
        "-S",
        &socket.display().to_string(),
        "new-session",
        "-d",
        "-s",
        name,
        "-c",
        &work.display().to_string(),
        "-P",
        "-F",
        ae::tmux::NEW_SESSION_IDENTITY_FORMAT,
    ]
    .map(str::to_owned);
    let output = super::phase2::capture_tmux(&args, &scratch);
    assert!(
        output.succeeded,
        "the create prints its identity: {output:?}"
    );
    let created =
        ae::tmux::interpret_new_session(true, &output.stdout).expect("the created identity");
    let live_server =
        ae::transport::observe_server_identity(&server).expect("the live server pair at creation");
    let live_session =
        ae::transport::observe_session_identity(&server, name).expect("the live session pair");
    assert_eq!(
        created.server, live_server,
        "the create's server pair is the server that ran it"
    );
    assert_eq!(
        created.session, live_session,
        "the create's session pair is the session it made"
    );
    // Replace the whole server and recreate the name: ids and pane may collide.
    replace_server(&socket, &scratch, name);
    if let Some(later) = ae::session_launch::pane_proven_identity(&server, &created.pane) {
        assert_ne!(
            later.server, created.server,
            "a later capture cannot claim the creating server"
        );
    }
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    let creation_proof = ae::session_launch::ProvenIdentity {
        server: created.server.clone(),
        session: created.session.clone(),
    };
    assert_eq!(
        ae::session_launch::seed_session_uuid(&server, &creation_proof, uuid),
        ae::session_launch::SeedOutcome::Vacant,
        "the creation-time proof cannot seed the replacement"
    );
    assert_eq!(
        ae::transport::observe_option_reading(&server, name, ae::theme::SESSION_ID_OPTION),
        ae::tmux::OptionReading::Vacant,
        "the replacement stays vacant"
    );
}

/// The outcome is a FINAL STATE, never a causal claim: an option that already
/// held this UUID reads `Recorded` exactly like one this call wrote, and a
/// different nonempty value reads `Held` — the guarded branch refused and
/// nothing was overwritten.
#[test]
fn the_uuid_outcome_reports_the_final_state_not_a_cause() {
    let scratch = scratch("uuid-outcome");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the outcome states cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let server = ServerId::Selected(Selector::Socket(socket.clone()));
    let name = "outcome";
    let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    let other = "fa4a9b3e-0000-4000-8000-000000000000";
    assert!(tmux(&socket, &scratch, &["new-session", "-d", "-s", name]).0);
    let identity = live_proven_identity(&server, name);

    assert!(
        tmux(
            &socket,
            &scratch,
            &["set-option", "-t", name, ae::theme::SESSION_ID_OPTION, uuid],
        )
        .0
    );
    assert_eq!(
        ae::session_launch::seed_session_uuid(&server, &identity, uuid),
        ae::session_launch::SeedOutcome::Recorded,
        "an already-equal value is the state Recorded, not a claim of a write"
    );
    assert_eq!(
        ae::transport::observe_session_option(&server, name, ae::theme::SESSION_ID_OPTION)
            .as_deref(),
        Some(uuid),
        "and the value is untouched"
    );

    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                name,
                ae::theme::SESSION_ID_OPTION,
                other
            ],
        )
        .0
    );
    assert_eq!(
        ae::session_launch::seed_session_uuid(&server, &identity, uuid),
        ae::session_launch::SeedOutcome::Held,
        "a different nonempty value is Held; nothing is overwritten"
    );
    assert_eq!(
        ae::transport::observe_session_option(&server, name, ae::theme::SESSION_ID_OPTION)
            .as_deref(),
        Some(other)
    );
}

/// Draw one dialog for a direct client; return its terminal bytes, with the
/// scratch path masked so no assertion can match the fixture's own path.
fn dialog_text(
    tag: &str,
    view: &str,
    title: &str,
    events: &str,
    memo: &str,
    width: usize,
    height: usize,
) -> String {
    let scratch = scratch(tag);
    assert!(tmux_present(&scratch), "tmux runs here");
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, tag);
    let dir = root.join("sessions").join(tag);
    fs::write(dir.join("events.jsonl"), events).unwrap_or_else(|error| panic!("plant: {error}"));
    fs::write(dir.join("memo.tsv"), memo).unwrap_or_else(|error| panic!("plant: {error}"));
    let record = scratch.join("dialog.terminal");
    let (client, _terminal) = direct_terminal_client(
        &socket, &scratch, &root, &config, tag, width, height, &record,
    );
    let facts = gather_show_facts(&socket, &scratch, tag, &client);
    let mut child = show_child(&socket, &scratch, &root, &config, &facts, Some(view));
    let raw = wait_for_drawn_dialog(&record, title)
        .unwrap_or_else(|| panic!("{tag} drew no {title} dialog"));
    let _ = child.kill();
    let _ = child.wait();
    // util-linux `script` echoes its COMMAND, socket path included, into the
    // record, and the scratch name encodes the start time (`WgAT9…` is
    // 2026-11-29 09h), so a short negative literal could match it (#356).
    String::from_utf8_lossy(&raw).replace(&scratch.display().to_string(), "<scratch>")
}

/// `show --activity` draws human records plus Close; a tick never renders.
#[test]
fn the_activity_dialog_draws_the_newest_human_records() {
    let text = dialog_text(
        "dlg-activity",
        "--activity",
        "Activity",
        "{\"ts\":\"x\",\"actor\":\"l\",\"action\":\"ask\",\"target\":\"w\",\"ref\":\"r\",\"summary\":\"M1\"}\n\
         {\"ts\":\"x\",\"actor\":\"l\",\"action\":\"relaunch\",\"target\":\"w\",\"summary\":\"M2\"}\n\
         {\"ts\":\"x\",\"actor\":\"w\",\"action\":\"nudge\",\"summary\":\"T9\"}\n",
        "",
        120,
        30,
    );
    assert!(
        text.contains("M1") && text.contains("M2") && text.contains("Close"),
        "{text}"
    );
    assert!(!text.contains("T9"), "a tick is not activity: {text}");
}

/// `show --activity` draws a reseat record: the seat move reaches a human eye.
#[test]
fn the_activity_dialog_draws_a_reseat() {
    let text = dialog_text(
        "dlg-activity-reseat",
        "--activity",
        "Activity",
        "{\"ts\":\"x\",\"actor\":\"human\",\"action\":\"reseat\",\"target\":\"w\",\
         \"summary\":\"M3\"}\n",
        "",
        120,
        30,
    );
    assert!(
        text.contains("M3") && text.contains("reseat") && text.contains("Close"),
        "{text}"
    );
}

/// `show --memos` draws the latest record per topic; superseded stays out.
#[test]
fn the_memos_dialog_draws_brief_latest_per_topic() {
    let text = dialog_text(
        "dlg-memos",
        "--memos",
        "Memos",
        "",
        "2026-09-17T08:00:00Z\tcl:lead\tdecision\tOLDM\n\
         2026-09-17T09:00:00Z\tcl:lead\tdecision\tNEWM\n",
        120,
        30,
    );
    assert!(text.contains("NEWM") && text.contains("Close"), "{text}");
    assert!(!text.contains("OLDM"), "superseded stays out: {text}");
}

/// `show --board` against a launched session with a synthetic claude store:
/// returns the drawn text plus the events bytes after the draw, so the
/// no-write promise is proven end to end.
#[allow(
    clippy::disallowed_methods,
    reason = "a test: reads back the launched meta and events it planted"
)]
fn board_dialog_text(
    tag: &str,
    turns: &[(&str, &str)],
    priors: &[&str],
    events: &str,
    width: usize,
    height: usize,
) -> (String, String) {
    let scratch = scratch(tag);
    assert!(tmux_present(&scratch), "tmux runs here");
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    write_state_fixture_config(&project, &config);
    launch_ae_session(&socket, &scratch, &root, &project, &config, tag);
    let dir = root.join("sessions").join(tag);
    fs::write(dir.join("events.jsonl"), events).unwrap_or_else(|error| panic!("plant: {error}"));
    // A synthetic transcript store, invented here: the launched meta gains
    // the harness rows pointing at it.
    let store = scratch.join("board-store");
    let work = store.join("projects").join("work");
    assert!(fs::create_dir_all(&work).is_ok());
    let current = "0199c0de-dddd-4890-abcd-ef0123456789";
    let mut transcript = String::new();
    for (ts, content) in turns {
        let escaped = content
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        let _ = writeln!(
            transcript,
            "{{\"type\":\"user\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"user\",\"content\":\"{escaped}\"}}}}"
        );
    }
    fs::write(work.join(format!("{current}.jsonl")), transcript)
        .unwrap_or_else(|error| panic!("transcript: {error}"));
    let meta_path = dir.join("meta");
    let meta = fs::read_to_string(&meta_path).unwrap_or_else(|error| panic!("meta: {error}"));
    let seat = meta
        .lines()
        .find_map(|line| line.strip_prefix("seat."))
        .unwrap_or_else(|| panic!("no seat row in launched meta: {meta}"));
    let slot = seat
        .split_once('=')
        .unwrap_or_else(|| panic!("seat row shape: {seat}"))
        .0
        .to_owned();
    // Drop any harness rows the launch wrote for this slot: the plant below
    // is the only claim on it, never a duplicate.
    let mut meta = meta
        .lines()
        .filter(|line| {
            !line.starts_with(&format!("harness_session.{slot}="))
                && !line.starts_with(&format!("agent_bin.{slot}="))
                && !line.starts_with(&format!("config_home.{slot}="))
                && !line.starts_with(&format!("harness_session_prior.{slot}="))
        })
        .collect::<Vec<_>>()
        .join("\n");
    meta.push('\n');
    let _ = writeln!(
        meta,
        "harness_session.{slot}={current}\nagent_bin.{slot}=claude\nconfig_home.{slot}={}",
        store.display()
    );
    if !priors.is_empty() {
        let _ = writeln!(meta, "harness_session_prior.{slot}={}", priors.join(","));
    }
    fs::write(&meta_path, meta).unwrap_or_else(|error| panic!("meta rows: {error}"));
    let record = scratch.join("dialog.terminal");
    let (client, _terminal) = direct_terminal_client(
        &socket, &scratch, &root, &config, tag, width, height, &record,
    );
    let facts = gather_show_facts(&socket, &scratch, tag, &client);
    let mut child = show_child(&socket, &scratch, &root, &config, &facts, Some("--board"));
    let raw = wait_for_drawn_dialog(&record, "Board")
        .unwrap_or_else(|| panic!("{tag} drew no Board dialog"));
    let _ = child.kill();
    let _ = child.wait();
    let after = fs::read_to_string(dir.join("events.jsonl"))
        .unwrap_or_else(|error| panic!("reread: {error}"));
    (String::from_utf8_lossy(&raw).into_owned(), after)
}

/// `show --board` draws the newest human previews plus Close, and leaves the
/// events file byte-equal.
#[test]
fn the_board_dialog_draws_newest_human_turns_end_to_end() {
    let events = "{\"ts\":\"2026-09-17T08:00:00Z\",\"actor\":\"lead\",\"action\":\"state\",\"ref\":\"working\",\"summary\":\"e1\"}\n";
    let (text, after) = board_dialog_text(
        "dlg-board",
        &[
            ("2026-09-17T08:00:00Z", "first sketch of the plan"),
            ("2026-09-17T09:00:00Z", "revised sketch\nwith a second line"),
        ],
        &[],
        events,
        120,
        30,
    );
    assert!(
        text.contains("first sketch of the plan") && text.contains("revised sketch"),
        "{text}"
    );
    assert!(text.contains("+1 lines"), "dropped line named: {text}");
    assert!(text.contains("Close"), "{text}");
    assert_eq!(after, events, "opening the dialog writes nothing");
}

/// A tiny client still gets a drawable Board: the coverage summary with its
/// count, and Close.
#[test]
fn the_board_dialog_summarizes_coverage_at_a_small_client() {
    let (text, _) = board_dialog_text(
        "dlg-board-small",
        &[
            ("2026-09-17T08:00:00Z", "alpha words"),
            ("2026-09-17T08:10:00Z", "beta words"),
            ("2026-09-17T08:20:00Z", "gamma words"),
        ],
        &[
            "0199c0de-eeee-4890-abcd-ef0123456789",
            "0199c0de-ffff-4890-abcd-ef0123456789",
        ],
        "",
        60,
        6,
    );
    assert!(
        text.contains("coverage: +2 notes (partial board)"),
        "{text}"
    );
    assert!(text.contains("Close"), "{text}");
}

/// Turn content draws at the minimum geometry: one turn at 60x6 renders
/// its preview plus Close on a real client.
#[test]
fn the_board_dialog_draws_a_turn_at_minimum_geometry() {
    let (text, _) = board_dialog_text(
        "dlg-board-min",
        &[("2026-09-17T08:00:00Z", "minimum geometry words")],
        &[],
        "",
        60,
        6,
    );
    assert!(text.contains("minimum geometry words"), "{text}");
    assert!(text.contains("Close"), "{text}");
}

/// Wide planted rows for the row-pick test: the child must cover the row
/// point, as a human's long reasons do — a narrow centred child would dodge
/// the release and the test would pass vacuously.
fn plant_wide_dialog_content(root: &Path, session: &str) {
    let wide = "w".repeat(120);
    let events = format!(
        "{{\"ts\":\"2026-09-17T08:00:00Z\",\"actor\":\"lead\",\"action\":\"state\",\"ref\":\"working\",\"summary\":\"{wide}\"}}\n\
         {{\"ts\":\"2026-09-17T08:01:00Z\",\"actor\":\"lead\",\"action\":\"ask\",\"target\":\"w\",\"ref\":\"r1\",\"summary\":\"{wide}\"}}\n\
         {{\"ts\":\"2026-09-17T08:02:00Z\",\"actor\":\"lead\",\"action\":\"done\",\"summary\":\"{wide}\"}}\n"
    );
    fs::write(
        root.join("sessions").join(session).join("events.jsonl"),
        events,
    )
    .unwrap_or_else(|error| panic!("plant events: {error}"));
    let mut memo = format!("2026-09-17T08:00:00Z\tcl:lead\tdecision\t{wide}\n");
    for (hour, topic) in ["goal", "parking", "t1", "t2", "t3", "t4", "t5", "t6"]
        .iter()
        .enumerate()
    {
        let _ = writeln!(
            memo,
            "2026-09-17T{:02}:00:00Z\tcl:lead\t{topic}\t{wide}",
            hour + 9
        );
    }
    fs::write(root.join("sessions").join(session).join("memo.tsv"), memo)
        .unwrap_or_else(|error| panic!("plant memo: {error}"));
}

/// A mouse row-pick must leave the child open: the press chooses the row, and
/// the trailing release must not close the child it just opened (issue #139).
/// On the 3.4 floor the rows are keyboard-only, so the key opens instead.
/// Run explicitly: `TMUX_TMPDIR=$(mktemp -d) env -u TMUX -u TMUX_PANE cargo
/// test --locked --test it clicking_a_dialog_row -- --ignored`. A PASS means
/// tmux fixed the release delivery upstream — revisit display-popup dialogs.
#[test]
#[ignore = "upstream tmux limit (issue #139): a release on a fresh -M -O child closes it; run explicitly"]
fn clicking_a_dialog_row_keeps_the_child_open_after_the_release() {
    let scratch = scratch("dlg-click-stays");
    if !tmux_present(&scratch) {
        let _ = fs::remove_dir_all(&scratch);
        panic!("tmux is not runnable here, so the row-pick release cannot be proven");
    }
    let socket = scratch.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: scratch.clone(),
    };
    let root = scratch.join("state");
    let project = scratch.join("project");
    let config = scratch.join("config");
    assert!(fs::create_dir_all(&project).is_ok());
    assert!(
        fs::write(
            &config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
        )
        .is_ok()
    );
    for session in ["dlg-clicked", "dlg-viewed"] {
        launch_ae_session(&socket, &scratch, &root, &project, &config, session);
    }
    plant_wide_dialog_content(&root, "dlg-clicked");
    let listing = tmux(
        &socket,
        &scratch,
        &["list-sessions", "-F", "#{session_name}|#{session_id}"],
    )
    .1;
    let clicked_id = listing
        .lines()
        .find_map(|line| line.strip_prefix("dlg-clicked|"))
        .unwrap_or_else(|| panic!("the clicked session is on the server: {listing}"))
        .to_owned();
    assert!(
        tmux(
            &socket,
            &scratch,
            &[
                "set-option",
                "-t",
                "dlg-viewed",
                "status-format[1]",
                &format!("#[range=session|{clicked_id}] C #[norange]"),
            ],
        )
        .0,
        "set a deterministic session range"
    );
    let viewer = "dlg-viewer";
    let client = nested_client(&socket, &scratch, "dlg-viewed", viewer);
    std::thread::sleep(Duration::from_millis(600));
    let mouse = menu_mouse(&socket);
    // Soft verdicts: one run names EVERY row that flashes, not stop at
    // the first — the Stop row's survival is geometry luck (residual R1),
    // the dialog rows' flash is the bug.
    let mut flashed: Vec<&str> = Vec::new();
    for (row, key, marker) in [
        ("Activity…", "a", "Close"),
        ("Memos…", "m", "Close"),
        ("Stop session...", "s", "Cancel"),
    ] {
        let menu = open_context_menu(&socket, &scratch, viewer, &client);
        if mouse {
            // Mid-row, not the label start: a centred child narrower than the
            // root dodges an edge click, as a human's wide rows do not.
            let (row_y, row_x) = menu
                .lines()
                .enumerate()
                .find_map(|(y, line)| line.find(row).map(|x| (y + 1, x + 10)))
                .unwrap_or_else(|| panic!("{row} row coordinates: {menu}"));
            mouse_event(&socket, &scratch, viewer, 35, row_x, row_y, 'M');
            mouse_event(&socket, &scratch, viewer, 0, row_x, row_y, 'M');
            // A long hold: the child draws DURING the hold, so the release
            // meets an open child deterministically — no spawn race.
            std::thread::sleep(Duration::from_secs(2));
            mouse_event(&socket, &scratch, viewer, 0, row_x, row_y, 'm');
        } else {
            assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, key]).0);
        }
        std::thread::sleep(Duration::from_secs(1));
        let shown = tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1;
        if !shown.contains(marker) {
            flashed.push(row);
        }
        assert!(tmux(&socket, &scratch, &["send-keys", "-t", viewer, "c"]).0);
        wait_for(
            &format!("the {row} child dismissed by key"),
            || tmux(&socket, &scratch, &["capture-pane", "-p", "-t", viewer]).1,
            |seen| !seen.contains(marker),
        );
    }
    assert!(
        flashed.is_empty(),
        "these rows flashed their child on a mouse row-pick: {flashed:?}"
    );
}

/// A 40-record journal with an over-cap actor and long text keeps newest rows
/// plus Close on tall/short/narrow clients; the tall case pins the row count.
#[test]
fn the_activity_dialog_keeps_newest_rows_on_tall_short_and_narrow_clients() {
    let mut events = String::new();
    let filler = "z".repeat(190);
    for n in 0..40 {
        let kind = if n == 39 {
            "ask"
        } else if n == 0 {
            "reply"
        } else {
            "done"
        };
        let ts = if n == 39 { "2026-09-17T08:00:00Z" } else { "x" };
        writeln!(
            events,
            "{{\"ts\":\"{ts}\",\"actor\":\"averylongactornameovercap\",\"action\":\"{kind}\",\"summary\":\"ROW{n:02}{filler}\"}}"
        )
        .unwrap();
    }
    let sizes = [
        ("dlg-activity-40", 120, 30),
        ("dlg-activity-short", 120, 12),
        ("dlg-activity-narrow", 40, 8),
    ];
    for (tag, width, height) in sizes {
        let text = dialog_text(tag, "--activity", "Activity", &events, "", width, height);
        assert!(text.contains("Close"), "{text}");
        assert!(!text.contains(" d · "), "tmux left-trimmed an age: {text}");
        assert!(
            text.contains("averylongactorn…"),
            "capped actor missing: {text}"
        );
        assert!(text.contains("- · "), "unknown age invisible: {text}");
        if width == 40 {
            assert!(text.contains("ask"), "newest kind missing: {text}");
            assert!(!text.contains("reply"), "oldest kind survived: {text}");
            assert!(!text.contains("ROW"), "text should drop at 40 cols: {text}");
        } else {
            assert!(text.contains("ROW39"), "newest row missing: {text}");
            assert!(!text.contains("ROW00"), "oldest row survived: {text}");
            assert!(
                text.contains("d · averylongactorn…"),
                "known age invisible: {text}"
            );
        }
        if width == 120 && height == 30 {
            let kept = text.matches("ROW").count();
            assert!((23..=27).contains(&kept), "tall keeps ~25 rows, got {kept}");
        }
    }
}

/// Eight capped topics with long text draw newest plus Close on tall and
/// narrow clients — the narrow case drops the oldest topics to fit.
#[test]
fn the_memos_dialog_draws_eight_topics_on_tall_and_narrow_clients() {
    let mut memo = String::new();
    let filler = "z".repeat(190);
    for n in 0..8 {
        let ts = if n == 3 {
            "bad-ts".to_owned()
        } else {
            format!("2026-09-17T0{n}:00:00Z")
        };
        writeln!(memo, "{ts}\tcl:lead\taverylongtopicname{n}\tTK{n}Q{filler}").unwrap();
    }
    let sizes = [("dlg-memos-8", 120, 30), ("dlg-memos-narrow", 40, 8)];
    for (tag, width, height) in sizes {
        let text = dialog_text(tag, "--memos", "Memos", "", &memo, width, height);
        assert!(text.contains("Close"), "{text}");
        assert!(!text.contains(" d · "), "tmux left-trimmed an age: {text}");
        assert!(
            text.contains("averylongtopicn…"),
            "capped topic missing: {text}"
        );
        if width == 120 {
            assert!(text.contains("- · "), "unknown age invisible: {text}");
            for n in 0..8 {
                assert!(
                    text.contains(&format!("TK{n}")),
                    "topic TK{n} missing: {text}"
                );
            }
        } else {
            assert!(text.contains("TK7"), "newest topic missing: {text}");
            assert!(!text.contains("TK0"), "oldest topic survived: {text}");
        }
    }
}

/// Cell clipping has exactly one implementation: the cutter definition lives
/// once, and only its home plus the dialog renderer ever name it directly.
/// The prose projector delegates to it for the named callers pinned below.
#[allow(
    clippy::disallowed_methods,
    reason = "the inventory guard reads the crate's own sources; it proves where a name may appear"
)]
#[test]
fn cell_clipping_runs_through_the_one_cutter() {
    fn walk(dir: &Path, needle: &str, def: &str, holders: &mut Vec<String>, defs: &mut usize) {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needle, def, holders, defs);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = fs::read_to_string(&path).unwrap_or_default();
                if text.contains(needle) {
                    holders.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
                *defs += usize::from(text.contains(def));
            }
        }
    }
    // Concatenated so this guard file never literally holds the needles.
    let needle = ["clip", "_to_width("].concat();
    let def = ["fn clip", "_to_width"].concat();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut holders, mut defs) = (Vec::new(), 0);
    walk(&root.join("src"), &needle, &def, &mut holders, &mut defs);
    walk(&root.join("tests"), &needle, &def, &mut holders, &mut defs);
    holders.sort();
    assert!(!holders.is_empty(), "the guard scanned nothing");
    assert_eq!(
        holders,
        ["event_text.rs".to_owned(), "session_menu.rs".to_owned()],
        "a second clipper appeared"
    );
    assert_eq!(defs, 1, "the cutter is defined more than once");
    // The prose projector over the same cutter: one definition, six callers.
    // It clips the nudge body, menu/question labels, `requests` excerpts,
    // startup dialog warnings and the quota view's scope heads and elided names.
    // The digest drops the key hint and clips the cleaned pane question to 60 columns.
    let head_needle = ["clip", "_head("].concat();
    let head_def = ["fn clip", "_head"].concat();
    let (mut head_holders, mut head_defs) = (Vec::new(), 0);
    walk(
        &root.join("src"),
        &head_needle,
        &head_def,
        &mut head_holders,
        &mut head_defs,
    );
    walk(
        &root.join("tests"),
        &head_needle,
        &head_def,
        &mut head_holders,
        &mut head_defs,
    );
    head_holders.sort();
    assert_eq!(
        head_holders,
        [
            "accounting.rs".to_owned(),
            "digest.rs".to_owned(),
            "event_text.rs".to_owned(),
            "menu.rs".to_owned(),
            "requests.rs".to_owned(),
            "startup.rs".to_owned(),
            "view.rs".to_owned(),
        ],
        "the prose projector gained an unnamed caller"
    );
    assert_eq!(
        head_defs, 1,
        "the prose projector is defined more than once"
    );
}

#[test]
fn bang_popup_args_on_isolated_tmux_server_reports_missing_client_never_bad_flags() {
    let root = scratch("bang-popup");
    if !tmux_present(&root) {
        return;
    }
    let socket = root.join("s");
    let _cleanup = Cleanup {
        socket: socket.clone(),
        scratch: root.clone(),
    };
    let dir = root.join("work");
    fs::create_dir_all(&dir).expect("work dir");
    replace_server(&socket, &dir, "s");
    let server = ServerId::Selected(Selector::Socket(socket));
    let args = ae::console::shell::popup_args(
        &server,
        "/dev/nonexistent",
        dir.to_str().expect("utf8 path"),
        r"find . -maxdepth 0 -exec printf '%s\n' {} \;",
    )
    .expect("popup args");
    let output = super::phase2::capture_tmux(&args, &dir);
    let lowered = output.stderr.to_ascii_lowercase();
    assert!(
        !output.succeeded,
        "no client attached -> display-popup exits non-zero"
    );
    assert!(
        lowered.contains("can't find client"),
        "expected client lookup failure, got stderr: {:?}",
        output.stderr
    );
    assert!(
        !lowered.contains("unknown") && !lowered.contains("usage"),
        "display-popup flags rejected by tmux: {:?}",
        output.stderr
    );
}

/// #248: one real tmux server with two ae sessions and a nested client that
/// views the one that is NOT clicked, so every End step has to carry the
/// clicked session. The server is gone when the world drops.
struct EndWorld {
    scratch: PathBuf,
    socket: PathBuf,
    root: PathBuf,
    clicked: &'static str,
    viewed: &'static str,
    viewer: &'static str,
    client: String,
    dir: PathBuf,
    archive: PathBuf,
    _cleanup: Cleanup,
}

impl EndWorld {
    fn new(
        tag: &str,
        clicked: &'static str,
        viewed: &'static str,
        client_pane: &'static str,
    ) -> Self {
        let scratch = scratch(tag);
        if !tmux_present(&scratch) {
            let _ = fs::remove_dir_all(&scratch);
            panic!("tmux is not runnable here, so the End menu chain cannot be proven");
        }
        let socket = scratch.join("s");
        let cleanup = Cleanup {
            socket: socket.clone(),
            scratch: scratch.clone(),
        };
        let root = scratch.join("state");
        let project = scratch.join("project");
        let config = scratch.join("config");
        write_state_fixture_config(&project, &config);
        for session in [clicked, viewed] {
            launch_ae_session(&socket, &scratch, &root, &project, &config, session);
        }
        let id = listing_id(&socket, &scratch, clicked);
        point_session_range_at(&socket, &scratch, viewed, &id);
        let client = nested_client(&socket, &scratch, viewed, client_pane);
        let dir = root.join("sessions").join(clicked);
        let meta = ae::meta::Meta::parse(&fixture_text(&dir.join("meta")));
        let Some(uuid) = meta.session_id() else {
            panic!("the clicked session has no UUID");
        };
        let archive = root.join("archive").join(uuid);
        Self {
            scratch,
            socket,
            root,
            clicked,
            viewed,
            viewer: client_pane,
            client,
            dir,
            archive,
            _cleanup: cleanup,
        }
    }

    fn capture(&self) -> String {
        tmux(
            &self.socket,
            &self.scratch,
            &["capture-pane", "-p", "-t", self.viewer],
        )
        .1
    }

    fn key(&self, key: &str) {
        let sent = tmux(
            &self.socket,
            &self.scratch,
            &["send-keys", "-t", self.viewer, key],
        );
        assert!(sent.0, "key {key} on {}: {}", self.viewer, sent.1);
    }

    /// A right-click on the clicked session, then `e`: the End question.
    fn question(&self) -> String {
        let menu = open_context_menu(&self.socket, &self.scratch, self.viewer, &self.client);
        assert!(menu.contains("End session"), "{menu}");
        self.key("e");
        let clicked = self.clicked;
        wait_for(
            "the End question on the clicking client",
            || self.capture(),
            |seen| seen.contains("Cancel") && seen.contains(&format!("End '{clicked}' now")),
        )
    }

    /// Wait until the End owner has archived and unregistered the session.
    fn wait_ended(&self) -> String {
        let ended = wait_for(
            "the End owner archives and unregisters the clicked session",
            || format!("{}\n{}", events_of(&self.archive), self.capture()),
            |seen| seen.contains("end-request") && !state_kept(&self.dir),
        );
        assert!(session_gone(&self.socket, &self.scratch, self.clicked));
        assert!(state_kept(&self.root.join("sessions").join(self.viewed)));
        ended
    }
}

/// #248: the End menu takes the clicked server under another spelling of the
/// same socket. The session records its tmux server as a symlink to the
/// socket the client clicked on, so the two selectors differ in spelling and
/// name one server: End must still archive and unregister it. An equal
/// spelling passes without the proof, so only a second spelling tells the
/// recorded-server check from one that refuses whenever the proof says "same".
#[test]
fn an_end_menu_accepts_another_spelling_of_the_clicked_server() {
    let world = EndWorld::new(
        "end-spelling",
        "spell-clicked",
        "spell-viewed",
        "spell-viewer",
    );
    let alias = world.scratch.join("alias");
    std::os::unix::fs::symlink(&world.socket, &alias).expect("a second spelling of the socket");
    assert_ne!(alias, world.socket);
    assert!(ae::meta::rewrite(&world.dir, "tmux_server", alias.to_str()).is_ok());

    let question = world.question();
    assert!(!question.contains("different tmux server"), "{question}");
    world.key("E");
    let ended = world.wait_ended();
    assert!(!ended.contains("different tmux server"), "{ended}");
}

/// #248: an End that started says nothing about a start that failed. The
/// client records every byte it draws, so a message that has since expired
/// is still in the record, and a confirmed End on a healthy server must leave
/// no "could not start" line there.
#[test]
fn a_confirmed_end_that_started_draws_no_could_not_start_message() {
    let world = EndWorld::new("end-quiet", "quiet-clicked", "quiet-viewed", "quiet-viewer");
    let record = record_client(&world.socket, &world.scratch, world.viewer);
    world.question();
    world.key("E");
    world.wait_ended();
    // The apply step reports a failed start right after it hands the end to the
    // detached owner, so a wrong report is on the client within moments of it.
    std::thread::sleep(Duration::from_secs(2));
    // An empty needle is in any record, so this reads everything drawn so far.
    let drawn = wait_drawn(&record, 0, "");
    assert!(
        drawn.contains("quiet-clicked"),
        "the record must hold the End question, or it proves nothing: {drawn:?}"
    );
    assert!(
        !drawn.contains("could not start"),
        "a started End was reported as not started; the client drew: {drawn:?}"
    );
}

#[path = "endmenu_tmux_spec.rs"]
mod endmenu_tmux_spec;
