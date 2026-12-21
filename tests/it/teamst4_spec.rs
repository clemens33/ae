//! Frozen T4 acceptance tests (non-`cfg(test)` public API, bootstrapped
//! damaged-told refusal, AT19 redaction on persisted state, and source-census
//! guards).
//!
//! Oracle: the Teams bridge design, slice T4, the T4 public interface, AT19
//! redaction on T4 surfaces, and the single-send-path / local-notice / layer
//! invariants.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance owns private scratch files and reads product source via source_view"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use ae::teams::{
    CURSOR_FILE, Client, OutboundError, OutboundNotice, OutboundPass, OutboundStatus, Pumps,
    Settings, TOLD_FILE, Worker, load_settings, rebaseline,
};

use super::cli::OwnedScratch;
use crate::support::source_view;

const FAKE_KEY: &str = "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
const FAKE_TEAM: &str = "team-synthetic-alpha-001";
const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
const FAKE_ENDPOINT: &str = "https://gateway.example.test/v1/mcp";

fn https_config() -> String {
    let mut text = String::new();
    let _ = writeln!(text, "[teams]");
    let _ = writeln!(text, "enabled = true");
    let _ = writeln!(text, "endpoint = {FAKE_ENDPOINT}");
    let _ = writeln!(text, "key_file = ~/gateway.key");
    let _ = writeln!(text, "target_file = ~/teams-target.env");
    let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
    let _ = writeln!(text, "allowed_user_ids = {FAKE_ACCOUNT}");
    let _ = writeln!(text, "call_tool = example__call_tool");
    let _ = writeln!(text, "tool_arg = tool");
    let _ = writeln!(text, "args_arg = args");
    let _ = writeln!(text, "query_arg = query_note");
    let _ = writeln!(text, "context_arg = call_note");
    let _ = writeln!(text, "profile_tool = example__profile__me");
    let _ = writeln!(text, "list_tool = example__channel__list");
    let _ = writeln!(text, "send_tool = example__channel__post");
    let _ = writeln!(text, "self_marker = [example-bridge-marker]");
    let _ = writeln!(text, "poll_secs = 60");
    let _ = writeln!(text, "scope = orchestrator");
    text
}

fn collect_state_text(dir: &Path) -> String {
    fn walk(dir: &Path, out: &mut String) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                walk(&path, out);
            } else if let Ok(text) = fs::read_to_string(&path) {
                out.push_str(&text);
                out.push('\n');
            }
        }
    }
    let mut combined = String::new();
    walk(dir, &mut combined);
    combined
}

#[test]
fn public_t4_api_types_constants_damaged_told_and_redaction() {
    type Pass =
        fn(&mut Pumps, &mut Worker, i64, &dyn ae::telegram::routing::World, &Path) -> OutboundPass;
    type Rebaseline = fn(&Path, &str, &[PathBuf], Option<&Path>) -> Result<(), OutboundError>;
    const fn assert_copy<T: Copy>() {}
    assert_copy::<OutboundError>();
    assert_copy::<OutboundStatus>();

    assert_eq!(CURSOR_FILE, "teams-outbound.cursor");
    assert_eq!(TOLD_FILE, "decide-told");

    let _: fn(&Path, &Settings, i64) -> Result<Pumps, OutboundError> = Pumps::new;
    let _: Pass = Pumps::pass;
    let _: fn(&Pumps) -> OutboundStatus = Pumps::status;
    let _: Rebaseline = rebaseline;

    let scratch = OwnedScratch::root("t4", "api");
    let home = scratch.path().join("home");
    fs::create_dir(&home).expect("create home");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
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
    let cfg = scratch.path().join("config");
    fs::write(&cfg, https_config()).expect("write config");
    let settings = load_settings(&cfg, &home)
        .expect("valid https settings")
        .expect("teams present");

    // Bootstrap genuine target provenance store and generation via Worker::open + rebaseline,
    // then corrupt genuine decide-told bytes so Pumps::new hits the damaged-told check directly.
    let state = scratch.path().join("teams");
    let digest = settings.binding_digest();
    let _worker = Worker::open(Client::new(settings.clone()), &state, 1_797_768_000)
        .expect("bootstrap target store");
    rebaseline(&state, &digest, &[], None).expect("write valid told set");
    let valid_told = fs::read_to_string(state.join(TOLD_FILE)).expect("genuine told bytes");
    fs::write(
        state.join(TOLD_FILE),
        format!("{valid_told}corrupt-trailer\n"),
    )
    .expect("corrupt genuine told");

    let err =
        Pumps::new(&state, &settings, 1_797_768_000).expect_err("damaged told set must refuse");
    assert_eq!(err, OutboundError::Damaged);

    let dumped = format!(
        "{}\n{err:?} {:?} {:?} {:?}",
        collect_state_text(&state),
        OutboundStatus::default(),
        OutboundNotice::DecideAmbiguous,
        OutboundNotice::CursorRefused {
            session: "orch".to_owned()
        }
    );
    for secret in [
        FAKE_KEY,
        FAKE_ENDPOINT,
        FAKE_TEAM,
        FAKE_CHANNEL,
        FAKE_ACCOUNT,
    ] {
        assert!(
            !dumped.contains(secret),
            "AT19: public T4 state/surface leaked `{secret}`: {dumped}"
        );
    }
}

#[test]
fn teams_t4_source_invariants() {
    let product = source_view::product();
    let t4_files: Vec<_> = product
        .files
        .iter()
        .filter(|file| {
            file.path == "src/l3_services/teams/outbound.rs"
                || file.path.starts_with("src/l3_services/teams/outbound/")
                || file.path == "src/l3_services/teams/decide.rs"
                || file.path.starts_with("src/l3_services/teams/decide/")
                || file.path == "src/l3_services/teams/echo.rs"
                || file.path.starts_with("src/l3_services/teams/echo/")
        })
        .collect();
    assert!(
        t4_files
            .iter()
            .any(|file| file.path == "src/l3_services/teams/outbound.rs"),
        "src/l3_services/teams/outbound.rs must be registered as a production module"
    );
    assert!(
        t4_files
            .iter()
            .any(|file| file.path == "src/l3_services/teams/decide.rs"),
        "src/l3_services/teams/decide.rs must be registered as a production module"
    );

    for file in &t4_files {
        for forbidden in [
            "ureq::",
            "Client::",
            "check_account(",
            "append_event(",
            "crate::console",
            "\"alerts\"",
            "\"halt\"",
        ] {
            assert!(
                !file.text.contains(forbidden),
                "T4 product code must go through Worker and write no journal/alert/halt directly (`{forbidden}` in {})",
                file.path
            );
        }
    }
}
