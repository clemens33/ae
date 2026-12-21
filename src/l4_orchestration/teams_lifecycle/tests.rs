//! Frozen T5a unit acceptance tests (U1-U8 + Addenda 1-2).

#![allow(
    clippy::disallowed_methods,
    reason = "unit acceptance owns private scratch files, inspects state files, and serves loopback HTTP"
)]

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

mod lifecycle_spec;
mod outage_turn_spec;
mod outbound_wiring_spec;
mod owner_intent_spec;
mod source_spec;
mod timers_halts_spec;

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

pub(super) const FAKE_KEY: &str =
    "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
pub(super) const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
pub(super) const OTHER_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000999";
pub(super) const FAKE_TEAM: &str = "team-synthetic-alpha-001";
pub(super) const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
pub(super) const LIST_TOOL: &str = "example__channel__list";
pub(super) const SEND_TOOL: &str = "example__channel__post";
pub(super) const BASE_TIME: i64 = 1_797_768_000;

pub(super) struct ScratchDir {
    pub(super) root: PathBuf,
}

impl ScratchDir {
    pub(super) fn new(tag: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(format!("/tmp/ae-t5a-{tag}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create unit scratch root");
        Self { root }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(super) fn read_text(path: &Path) -> String {
    let mut file = fs::File::open(path).expect("open text file");
    let mut text = String::new();
    file.read_to_string(&mut text).expect("read text file");
    text
}

pub(super) fn plant_settings_files(
    root: &Path,
    endpoint: &str,
    enabled: bool,
) -> crate::telegram::bridge::Paths {
    let home = root.join("h");
    let ae_home = root.join("ae");
    fs::create_dir_all(&home).expect("create home");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
    fs::create_dir_all(&ae_home).expect("create ae_home");
    let key = home.join("gateway.key");
    fs::write(&key, format!("{FAKE_KEY}\n")).expect("write key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).expect("chmod key");
    let target = home.join("teams-target.env");
    fs::write(
        &target,
        format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
    )
    .expect("write target");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("chmod target");
    let config = ae_home.join("config");
    let mut text = String::new();
    let _ = writeln!(text, "[workspace]\nmain = lead\n\n[teams]");
    let _ = writeln!(text, "enabled = {enabled}");
    let _ = writeln!(text, "endpoint = {endpoint}");
    let _ = writeln!(text, "key_file = {}", key.display());
    let _ = writeln!(text, "target_file = {}", target.display());
    let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
    let _ = writeln!(text, "allowed_user_ids = {FAKE_ACCOUNT}");
    let _ = writeln!(text, "call_tool = example__call_tool");
    let _ = writeln!(text, "tool_arg = tool");
    let _ = writeln!(text, "args_arg = args");
    let _ = writeln!(text, "query_arg = query_note");
    let _ = writeln!(text, "context_arg = call_note");
    let _ = writeln!(text, "profile_tool = example__profile__me");
    let _ = writeln!(text, "list_tool = {LIST_TOOL}");
    let _ = writeln!(text, "send_tool = {SEND_TOOL}");
    let _ = writeln!(text, "self_marker = [example-bridge-marker]");
    let _ = writeln!(text, "poll_secs = 60");
    let _ = writeln!(text, "scope = orchestrator");
    fs::write(&config, text).expect("write config");
    crate::telegram::bridge::Paths {
        ae_home,
        config,
        home,
    }
}
