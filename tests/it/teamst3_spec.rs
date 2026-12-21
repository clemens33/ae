//! Frozen T3 acceptance tests (non-`cfg(test)` public API & source-census guards).
//!
//! Oracle: the Teams bridge design, slice T3, section 2.5.4 fallback evidence,
//! section 2.9/AT23 local-only notice boundary, and AT19 redaction on public T3
//! surfaces.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance owns private scratch files and reads product source via source_view"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use ae::teams::{
    Client, Cycle, Effects, Live, Notice, OpenError, Resolution, ResolveError, Status, Unreadable,
    Worker, journal_claimed, journal_replayed, load_settings,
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

#[test]
fn public_t3_api_types_sensor_and_redaction() {
    const fn assert_copy<T: Copy>() {}
    const fn assert_effects<T: Effects>() {}
    assert_copy::<OpenError>();
    assert_copy::<ResolveError>();
    assert_copy::<Unreadable>();
    assert_effects::<Live>();

    let _: fn(&mut Worker, &str, Resolution) -> Result<(), ResolveError> = Worker::resolve;
    let _: fn(&Worker) -> Status = Worker::status;
    let _: fn(&mut Worker, i64, &dyn ae::telegram::routing::World, &dyn Effects) -> Cycle =
        Worker::cycle;

    let scratch = OwnedScratch::root("t3", "api");
    let session_dir = scratch.path().join("sessions").join("orch");
    fs::create_dir_all(&session_dir).expect("create session dir");
    assert_eq!(
        journal_replayed(&session_dir, "0199c0de-1111-4890-abcd-ef0123456789", "ae-1"),
        Ok(false)
    );
    assert_eq!(journal_claimed(&session_dir, "ae-1"), Ok(false));
    fs::write(session_dir.join("events.jsonl"), "{\"partial\":").expect("write partial");
    assert_eq!(
        journal_replayed(&session_dir, "0199c0de-1111-4890-abcd-ef0123456789", "ae-1"),
        Err(Unreadable)
    );
    assert_eq!(journal_claimed(&session_dir, "ae-1"), Err(Unreadable));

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

    let state = scratch.path().join("teams");
    fs::create_dir_all(&state).expect("create teams state");
    fs::write(state.join("binding"), "not-a-valid-hex-digest\n").expect("corrupt binding");
    let err = Worker::open(Client::new(settings), &state, 1_797_768_000)
        .expect_err("damaged binding must refuse");
    assert_eq!(err, OpenError::Damaged);

    let _live = Live::new(scratch.path().to_path_buf(), home, cfg);
    let rendered = format!(
        "{err:?} {:?} {:?}",
        ResolveError::KnownId,
        Notice::ClockBack
    );
    for secret in [
        FAKE_KEY,
        FAKE_ENDPOINT,
        FAKE_TEAM,
        FAKE_CHANNEL,
        FAKE_ACCOUNT,
    ] {
        assert!(
            !rendered.contains(secret),
            "public T3 error/notice leaked `{secret}`: {rendered}"
        );
    }
}

#[test]
fn teams_t3_source_invariants_and_tracked_ordering() {
    let product = source_view::product();

    // Pin section 2.5.4 fallback precondition: tracked::run_pinned delivers input
    // BEFORE record_tracked_delivery_with_launches writes the journal ask row.
    let tracked = product
        .files
        .iter()
        .find(|file| file.path == "src/l2_model/tracked.rs")
        .expect("tracked.rs must be present in product source");
    let run_pinned = tracked
        .text
        .find("fn run_pinned(")
        .expect("tracked::run_pinned must exist");
    let tail = &tracked.text[run_pinned..];
    let deliver_at = tail
        .find("deliver_receipted_with(")
        .expect("run_pinned must call deliver_receipted_with");
    let record_at = tail
        .find("record_tracked_delivery_with_launches(")
        .expect("run_pinned must call record_tracked_delivery_with_launches");
    assert!(
        deliver_at < record_at,
        "tracked.rs delivers input before recording the journal row (section 2.5.4 fallback)"
    );

    let teams_files: Vec<_> = product
        .files
        .iter()
        .filter(|file| {
            file.path == "src/l3_services/teams.rs"
                || file.path.starts_with("src/l3_services/teams/")
        })
        .collect();
    assert!(
        teams_files
            .iter()
            .any(|file| file.path == "src/l3_services/teams/worker.rs"),
        "src/l3_services/teams/worker.rs must be registered as a production module"
    );

    for file in &teams_files {
        assert!(
            !file.text.contains("append_event("),
            "AT23: teams product code must never write journal chat rows directly: {}",
            file.path
        );
        assert!(
            !file.text.contains("crate::console"),
            "layer ratchet: teams (layer 3) must not reference crate::console (layer 5): {}",
            file.path
        );
        assert!(
            !file.text.contains("fn crash_at("),
            "test-only crash_at hook must stay under cfg(test): {}",
            file.path
        );
    }
}
