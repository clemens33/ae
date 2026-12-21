//! Plan items U3 (owner lock probe), U4 (unacknowledged start), and U5 (stop stamp/server refusals).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::session_tmux::{Op, argv};
use crate::transport::{self, fixture_tmux};

use super::super::{OwnerLock, TMUX_SESSION, intent, owner, probe_owner, run, start_with};
use super::{ScratchDir, plant_settings_files, read_text};

const STAMP_A: &str = "0199c0de-1111-4890-abcd-ef0123456789";
const STAMP_B: &str = "0199c0de-2222-4890-abcd-ef0123456789";

pub(super) struct TmuxGuard(pub(super) ServerId);

impl Drop for TmuxGuard {
    fn drop(&mut self) {
        let _ = fixture_tmux::end(&self.0);
    }
}

pub(super) fn start_sleep_session(server: &ServerId, work_dir: &Path, name: &str) {
    let command = vec!["exec sleep 60".to_owned()];
    let (ok, _) = transport::run_tmux_op(&argv(
        server,
        &Op::NewDaemonSession {
            name,
            work_dir: &work_dir.display().to_string(),
            command: &command,
        },
    ));
    assert!(ok, "start sleep session {name}");
}

pub(super) fn live_owner_for(server: &ServerId) -> owner::Owner {
    let socket = transport::observe_socket_path(server).expect("physical socket");
    let srv_id = transport::observe_server_identity(server).expect("server identity");
    let panes = transport::observe_watch_panes(server, TMUX_SESSION).expect("watch panes");
    let pane_pid = panes[0].pane_pid.expect("pane pid");
    let (ps_ok, ps_out) =
        transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pane_pid)).expect("run ps");
    assert!(ps_ok, "ps lstart failed");
    let identity = crate::procs::start_identity(&ps_out).expect("start identity");
    owner::Owner {
        socket,
        server_pid: srv_id.pid.parse().expect("server pid"),
        server_start: srv_id.start.parse().expect("server start"),
        pid: pane_pid,
        identity,
        stamp: STAMP_A.to_owned(),
        version: "2026.12.92".to_owned(),
    }
}

pub(super) fn plant_proven_running_owner(state: &Path, server: &ServerId) -> std::fs::File {
    fs::create_dir_all(state).expect("create state dir");
    let sid = transport::observe_session_id(server, TMUX_SESSION).expect("session id");
    assert!(transport::publish_option(
        server,
        crate::tmux::OptionScope::Session,
        &sid,
        "@ae_session_uuid",
        STAMP_A
    ));
    let rec = live_owner_for(server);
    let owner_path = state.join("owner");
    fs::write(&owner_path, owner::render(&rec).expect("render owner")).expect("write owner");
    fs::set_permissions(&owner_path, fs::Permissions::from_mode(0o600)).expect("chmod owner");
    crate::store::lock(&state.join("owner.lock"), Duration::ZERO).expect("hold owner.lock")
}

pub(super) fn server_tail(
    verb: &str,
    paths: &crate::telegram::bridge::Paths,
    sock: &Path,
) -> Vec<String> {
    [
        verb,
        "--config",
        &paths.config.display().to_string(),
        "--home",
        &paths.home.display().to_string(),
        "--server-kind",
        "socket",
        "--server",
        &sock.display().to_string(),
    ]
    .into_iter()
    .map(ToOwned::to_owned)
    .collect()
}

/// Plan item U3: `probe_owner` distinguishes `Absent` without creating files, `Free`, `Held`, and `Unprobed`.
#[test]
fn u3_probe_owner_absent_free_held_and_unprobed() {
    let scratch = ScratchDir::new("u3");
    let state = scratch.root.join("teams");

    assert!(matches!(probe_owner(&state), OwnerLock::Absent));
    assert!(!state.exists(), "Absent probe must not create state dir");

    fs::create_dir_all(&state).expect("create state dir");
    let marker = state.join("marker");
    fs::write(&marker, "keep").expect("write marker");
    assert!(matches!(probe_owner(&state), OwnerLock::Absent));
    assert!(!state.join("owner.lock").exists());
    assert_eq!(read_text(&marker), "keep");

    let lock_path = state.join("owner.lock");
    fs::write(&lock_path, "").expect("create empty lock file");
    assert!(matches!(probe_owner(&state), OwnerLock::Free(_)));

    let held = crate::store::lock(&lock_path, Duration::ZERO).expect("hold owner.lock");
    assert!(matches!(probe_owner(&state), OwnerLock::Held));
    drop(held);
    assert!(matches!(probe_owner(&state), OwnerLock::Free(_)));

    fs::remove_file(&lock_path).expect("remove lock file");
    fs::create_dir(&lock_path).expect("plant directory at owner.lock");
    assert!(matches!(probe_owner(&state), OwnerLock::Unprobed));
}

/// Plan item U4: `start_with` fails unacknowledged when a foreign `ae-teams` session exists without `owner.lock`.
#[test]
fn u4_unacknowledged_start_with_foreign_ae_teams_session_refuses_and_leaves_it_untouched() {
    let scratch = ScratchDir::new("u4");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
    let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
    let _guard = TmuxGuard(server.clone());
    start_sleep_session(&server, &scratch.root, TMUX_SESSION);

    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = start_with(
        &paths,
        &server,
        Path::new("/bin/sh"),
        Duration::from_millis(250),
        &mut out,
        &mut err,
    )
    .expect("start_with writes to memory buffers");
    let err_text = String::from_utf8_lossy(&err);
    assert_ne!(code, 0, "unacknowledged start must fail: {err_text}");
    assert!(
        err_text.contains("start not acknowledged"),
        "missing refusal text: {err_text}"
    );
    assert_eq!(
        crate::telegram_lifecycle::daemon_running_named(&server, TMUX_SESSION),
        Some(true),
        "foreign ae-teams session must stay alive"
    );
    let stamp = transport::observe_session_stamp(&server, TMUX_SESSION).expect("foreign stamp");
    assert!(
        stamp.uuid.is_empty(),
        "start must never stamp a foreign session: {:?}",
        stamp.uuid
    );
    assert_eq!(
        owner::read(&paths.ae_home.join("teams")),
        owner::Record::Absent,
        "no owner record written"
    );
}

/// Plan item U5: stop refuses with no kill when held owner stamp mismatches or server is unavailable.
#[test]
fn u5_stop_refuses_with_no_kill_on_stamp_mismatch_and_unavailable_server() {
    let scratch = ScratchDir::new("u5");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = paths.ae_home.join("teams");
    let sock = scratch.root.join("s");
    let server = ServerId::Selected(Selector::Socket(sock.clone()));
    let _guard = TmuxGuard(server.clone());
    start_sleep_session(&server, &scratch.root, TMUX_SESSION);
    let _held = plant_proven_running_owner(&state, &server);
    let rec = live_owner_for(&server);
    let sid = transport::observe_session_id(&server, TMUX_SESSION).expect("session id");

    assert!(transport::publish_option(
        &server,
        crate::tmux::OptionScope::Session,
        &sid,
        "@ae_session_uuid",
        STAMP_B
    ));
    let tail = server_tail("stop", &paths, &sock);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&paths.ae_home, &tail, &mut out, &mut err).expect("stop run");
    assert_ne!(code, 0, "stamp mismatch must refuse stop");
    assert!(String::from_utf8_lossy(&err).contains("no kill:"));
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: false })
    );
    assert_eq!(
        crate::telegram_lifecycle::daemon_running_named(&server, TMUX_SESSION),
        Some(true),
        "session must stay alive on stamp mismatch"
    );

    let dead_owner = owner::Owner {
        socket: scratch.root.join("missing-sock").display().to_string(),
        ..rec
    };
    fs::write(
        state.join("owner"),
        owner::render(&dead_owner).expect("render"),
    )
    .expect("write dead owner");
    fs::write(
        &paths.config,
        read_text(&paths.config).replace("false", "true"),
    )
    .expect("re-enable config");
    let (mut out2, mut err2) = (Vec::new(), Vec::new());
    let code2 = run(&paths.ae_home, &tail, &mut out2, &mut err2).expect("stop unavailable");
    assert_ne!(code2, 0, "unavailable server must refuse stop");
    assert!(String::from_utf8_lossy(&err2).contains("no kill:"));
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: false })
    );
}
