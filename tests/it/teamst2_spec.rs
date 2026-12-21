//! Frozen T2 acceptance tests r5 (non-`cfg(test)` integration & source-census guards).
//!
//! Oracle: the Teams bridge design, slice T2, and its acceptance tests 11, 14, 15, 17 and 19.
//! Proves the invariants that only a non-`cfg(test)` link against `libae` and the
//! shared `source_view::product()` can observe:
//! * production `ae::teams::load_settings` refuses plaintext loopback HTTP;
//! * `Failure`, `FailureKind`, `Op`, and `Halt` are `Copy` (cannot own text) and
//!   follow the §2.9 `is_not_sent()` / `halt_for()` matrix (incl. `KeyCustody` -> `Auth`);
//! * `Client::check_account` is part of the public API;
//! * AT19 redaction holds on the public `Settings`, `Client`, `SettingsError`, and
//!   `Failure` `Debug`/`Display` surfaces (key, endpoint, ids, account, tool names);
//! * T-one-site (`team_id`/`channel_id` built at one site), fifth `ureq::Agent`
//!   lock, zero production loopback exemption, and no printing in `src/l3_services/teams*`.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance owns private scratch files and reads product source via source_view"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use ae::teams::{Client, Failure, FailureKind, Halt, Op, load_settings};

use super::cli::OwnedScratch;
use crate::support::source_view;

const FAKE_KEY: &str = "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
const FAKE_TEAM: &str = "team-synthetic-alpha-001";
const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
const FAKE_ENDPOINT: &str = "https://gateway.example.test/v1/mcp";
const CALL_TOOL: &str = "example__call_tool";
const PROFILE_TOOL: &str = "example__profile__me";
const LIST_TOOL: &str = "example__channel__list";
const SEND_TOOL: &str = "example__channel__post";

fn config_with_endpoint(endpoint: &str) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "[teams]");
    let _ = writeln!(text, "enabled = true");
    let _ = writeln!(text, "endpoint = {endpoint}");
    let _ = writeln!(text, "key_file = ~/gateway.key");
    let _ = writeln!(text, "target_file = ~/teams-target.env");
    let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
    let _ = writeln!(text, "allowed_user_ids = user-owner-001");
    let _ = writeln!(text, "call_tool = {CALL_TOOL}");
    let _ = writeln!(text, "tool_arg = tool");
    let _ = writeln!(text, "args_arg = args");
    let _ = writeln!(text, "query_arg = query_note");
    let _ = writeln!(text, "context_arg = call_note");
    let _ = writeln!(text, "profile_tool = {PROFILE_TOOL}");
    let _ = writeln!(text, "list_tool = {LIST_TOOL}");
    let _ = writeln!(text, "send_tool = {SEND_TOOL}");
    let _ = writeln!(text, "self_marker = [example-bridge-marker]");
    let _ = writeln!(text, "poll_secs = 45");
    let _ = writeln!(text, "scope = orchestrator");
    text
}

#[test]
fn production_load_settings_refuses_plaintext_loopback_and_enforces_at17_and_at19() {
    let scratch = OwnedScratch::root("t2", "prod");
    let home = scratch.path().join("home");
    fs::create_dir(&home).expect("create home");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");

    let key_path = home.join("gateway.key");
    fs::write(&key_path, format!("{FAKE_KEY}\n")).expect("write key");
    fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).expect("chmod key");

    let target_path = home.join("teams-target.env");
    fs::write(
        &target_path,
        format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
    )
    .expect("write target");
    fs::set_permissions(&target_path, fs::Permissions::from_mode(0o600)).expect("chmod target");

    let config_path = scratch.path().join("config");
    for (config_val, leak_needle) in [
        ("http://127.0.0.1:8080/mcp", "http://127.0.0.1:8080/mcp"),
        ("http://[::1]:8080/mcp", "http://[::1]:8080/mcp"),
        (
            "http://gateway.example.test/mcp",
            "http://gateway.example.test/mcp",
        ),
        (
            "https://user:pass@gateway.example.test/mcp",
            "https://user:pass@gateway.example.test/mcp",
        ),
        (
            r#""https://gateway.example.test/mcp#frag""#,
            "https://gateway.example.test/mcp#frag",
        ),
    ] {
        fs::write(&config_path, config_with_endpoint(config_val)).expect("write bad config");
        let err = load_settings(&config_path, &home)
            .expect_err("production loader must refuse non-HTTPS or malformed endpoint");
        let rendered = format!("{err} | {err:?}");
        for secret in [leak_needle, FAKE_KEY, FAKE_TEAM, FAKE_CHANNEL, FAKE_ACCOUNT] {
            assert!(
                !rendered.contains(secret),
                "SettingsError leaked `{secret}`: {rendered}"
            );
        }
    }

    fs::write(&config_path, config_with_endpoint(FAKE_ENDPOINT)).expect("write https config");
    let settings = load_settings(&config_path, &home)
        .expect("valid HTTPS production config")
        .expect("teams block present");
    let settings_dbg = format!("{settings:?}");
    let client = Client::new(settings);
    let client_dbg = format!("{client:?}");
    for rendered in [settings_dbg, client_dbg] {
        for secret in [
            FAKE_KEY,
            FAKE_ENDPOINT,
            "gateway.example.test",
            FAKE_TEAM,
            FAKE_CHANNEL,
            FAKE_ACCOUNT,
            CALL_TOOL,
            PROFILE_TOOL,
            LIST_TOOL,
            SEND_TOOL,
        ] {
            assert!(
                !rendered.contains(secret),
                "Debug output leaked `{secret}`: {rendered}"
            );
        }
    }
}

#[test]
fn failure_types_are_copy_and_pin_section_2_9_matrix() {
    const fn assert_copy<T: Copy>() {}
    assert_copy::<Failure>();
    assert_copy::<FailureKind>();
    assert_copy::<Op>();
    assert_copy::<Halt>();
    let _: fn(&mut Client) -> Result<(), Failure> = Client::check_account;

    let send_cases = [
        (FailureKind::Auth, true, Some(Halt::Auth)),
        (FailureKind::Account, true, Some(Halt::Account)),
        (FailureKind::Target, true, Some(Halt::Target)),
        (FailureKind::RateLimited(7200), true, Some(Halt::Rate(7200))),
        (FailureKind::InvalidArgument, true, None),
        (FailureKind::Connect, true, None),
        (FailureKind::RefusedUnknown, false, Some(Halt::Send)),
        (FailureKind::Timeout, false, None),
        (FailureKind::Transport, false, None),
        (FailureKind::Malformed, false, None),
        (FailureKind::TooLarge, false, None),
        (FailureKind::Rpc, false, None),
        (FailureKind::Http(500), false, None),
        (FailureKind::Http(403), false, None),
    ];
    for (kind, not_sent, halt) in send_cases {
        let fail = Failure {
            kind,
            phase: Op::Send,
        };
        assert_eq!(
            fail.is_not_sent(),
            not_sent,
            "send is_not_sent for {kind:?}"
        );
        assert_eq!(fail.halt_for(), halt, "send halt_for for {kind:?}");
        assert!(
            !fail.to_string().is_empty(),
            "Display non-empty for {kind:?}"
        );
    }

    let list_inv = Failure {
        kind: FailureKind::InvalidArgument,
        phase: Op::List,
    };
    assert!(list_inv.is_not_sent());
    assert_eq!(list_inv.halt_for(), Some(Halt::Target));

    let hostile_cur = Failure {
        kind: FailureKind::HostileCursor,
        phase: Op::Preflight,
    };
    assert!(hostile_cur.is_not_sent());
    assert_eq!(hostile_cur.halt_for(), Some(Halt::Target));

    let custody = Failure {
        kind: FailureKind::KeyCustody,
        phase: Op::Preflight,
    };
    assert!(custody.is_not_sent());
    assert_eq!(custody.halt_for(), Some(Halt::Auth));

    let outbound_only = Failure {
        kind: FailureKind::OutboundOnly,
        phase: Op::Preflight,
    };
    assert!(outbound_only.is_not_sent());
    assert_eq!(outbound_only.halt_for(), None);

    for kind in [
        FailureKind::Rpc,
        FailureKind::Http(500),
        FailureKind::Timeout,
        FailureKind::Transport,
        FailureKind::Malformed,
        FailureKind::RefusedUnknown,
    ] {
        let preflight = Failure {
            kind,
            phase: Op::Profile,
        };
        assert!(
            preflight.is_not_sent(),
            "profile-phase {kind:?} must never mark send as dispatched"
        );
    }
}

#[test]
fn teams_module_source_invariants_and_public_hygiene() {
    let product = source_view::product();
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
            .any(|file| file.path == "src/l3_services/teams.rs"),
        "src/l3_services/teams.rs must be registered as a production module"
    );

    let combined: String = teams_files
        .iter()
        .map(|file| file.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let compact: String = combined.split_whitespace().collect();

    // T-one-site (§2.7, §7.5): team_id and channel_id built at exactly one site.
    assert_eq!(
        combined.matches("\"team_id\"").count(),
        1,
        "team_id JSON key must be constructed at exactly one site in src/l3_services/teams*"
    );
    assert_eq!(
        combined.matches("\"channel_id\"").count(),
        1,
        "channel_id JSON key must be constructed at exactly one site in src/l3_services/teams*"
    );
    assert_eq!(
        compact.matches("fntarget_args(").count(),
        1,
        "target_args must exist at exactly one site"
    );
    for file in teams_files
        .iter()
        .filter(|f| f.path == "src/l3_services/teams.rs" || f.path.ends_with("/client.rs"))
    {
        assert!(
            !file.text.contains("\"chat_id\""),
            "channel client must never build chat_id: {}",
            file.path
        );
    }

    // D7 fifth Agent site: locked identically to Telegram, no unlocked shortcuts.
    assert_eq!(
        compact.matches("Agent::new_with_config(").count(),
        1,
        "src/l3_services/teams* must build exactly one ureq::Agent"
    );
    for setting in [
        ".https_only(",
        ".proxy(None)",
        ".max_redirects(0)",
        ".max_idle_connections(0)",
        ".timeout_connect(",
        ".timeout_recv_response(",
        ".timeout_global(",
        "rustls::crypto::ring::default_provider()",
    ] {
        assert!(
            compact.contains(setting),
            "teams locked Agent missing {setting}"
        );
    }
    for forbidden in [
        "Agent::new_with_defaults",
        "Agent::with_parts",
        "new_agent()",
        "println!",
        "eprintln!",
        "dbg!",
        "print!",
        "eprint!",
        "honours_environment",
        "\"127.0.0.1\"",
        "\"[::1]\"",
    ] {
        assert!(
            !combined.contains(forbidden),
            "forbidden production token `{forbidden}` in src/l3_services/teams*"
        );
    }
}
