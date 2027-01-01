//! The DOORS — the capability boundary, asked of the tree rather than remembered.
//!
//! `clippy.toml` denies `std::process::Command` and a short list of `std::fs`
//! readers everywhere but a named few files. That deny is the boundary; these
//! are the tests that keep it honest, and they are gathered here because they
//! are about the CRATE, not about any one feature of it:
//!
//! * the boundary survives any lint relaxation, asked of clippy itself with
//!   `--force-warn` rather than of the source text;
//! * the counter that enumerates relaxation FORMS still sees the four shapes
//!   that have already beaten it, and sees exactly the ones present in the tree;
//! * `git` and `ps` each have exactly one product caller;
//! * a child process is run in exactly one place in the test harness, and is
//!   wrapped there;
//! * a production file names no higher layer of the crate than its own unless the
//!   allow-list pins that spelling, and the pins only shrink (`layers`).
//!
//! The suite has ONE child-process door, [`super::parity`]'s `Invocation` +
//! `capture::raw`, and the last test below is about that door.

#![allow(
    clippy::disallowed_methods,
    reason = "these read the crate's own source and config; the capability boundary is \
              about what PRODUCT code may reach"
)]

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;

use ae::json::{self, Value};

use crate::support::source_view;

/// One of reviewer4's round-4 injections against the parity harness, byte for
/// byte.
const RAW_STATUS_JUDGEMENT: &str = "        let output = command.output()?;
        if std::env::var_os(\"AE_PARITY_STATUS_JUDGE\").is_some() && !output.status.success() {
            return Err(io::Error::other(\"lane status differed\"));
        }
";

/// The `src/` files whose WHOLE text (tests included) holds `needle`, sorted.
/// The text is the shared loader's, so a file that cannot be read fails the
/// test by name instead of dropping out of the scan.
fn src_holders(needle: &str) -> Vec<String> {
    let mut found: Vec<String> = source_view::tree()
        .iter()
        .filter(|(path, text)| path.starts_with("src/") && text.contains(needle))
        .map(|(path, _)| path.clone())
        .collect();
    found.sort();
    found
}

/// `items` in sorted order, duplicates kept. An inventory assertion compares both sides
/// through it, so it pins the members and their count and not the order a path rename
/// leaves in a literal list.
fn sorted<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort();
    items
}

/// One file of the shared tree, whole.
fn tree_text(path: &str) -> &'static str {
    source_view::tree()
        .iter()
        .find(|(name, _)| name == path)
        .map_or_else(
            || panic!("{path} was not loaded"),
            |(_, text)| text.as_str(),
        )
}

/// `text` with comments, then literals, blanked to spaces: the offsets stay the
/// source's own and nothing a body search reads is prose or a string. A lexical
/// fault fails by `file:line`.
fn structural(file: &str, text: &str) -> String {
    source_view::without_comments(file, text)
        .and_then(|code| source_view::blank_literals(file, &code))
        .unwrap_or_else(|failure| panic!("{failure}"))
}

/// Every file clippy reports a `std::process::Command` in — asked SEMANTICALLY.
fn command_sites_reported_by_clippy() -> Vec<String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());

    // Its own target dir: the outer test run holds the normal one, and a guard
    // that blocks on someone else's lock is a guard that times out.
    #[allow(
        clippy::disallowed_types,
        reason = "the guard's own door: it must run clippy to ask clippy anything"
    )]
    let output = std::process::Command::new(cargo)
        .current_dir(manifest)
        .env("CARGO_INCREMENTAL", "0")
        .args([
            "clippy",
            "--quiet",
            "--locked",
            "--all-targets",
            "--all-features",
            "--message-format=json",
        ])
        .arg("--target-dir")
        .arg(manifest.join("target").join("force-warn-guard"))
        .args(["--", "--force-warn", "clippy::disallowed_types"])
        .output()
        .unwrap_or_else(|err| panic!("this guard needs cargo and clippy on PATH: {err}"));

    assert!(
        output.status.success(),
        "clippy did not run: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut sites = Vec::new();
    for line in stdout.lines() {
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = json::parse(line) else {
            continue;
        };
        if value.get_str("reason") != Some("compiler-message") {
            continue;
        }
        let Some(message) = value.get("message") else {
            continue;
        };
        if message.get("code").and_then(|code| code.get_str("code"))
            != Some("clippy::disallowed_types")
        {
            continue;
        }
        let Some(Value::Arr(spans)) = message.get("spans") else {
            continue;
        };
        for span in spans {
            if span.get("is_primary") != Some(&Value::Bool(true)) {
                continue;
            }
            if let Some(file) = span.get_str("file_name") {
                sites.push(file.to_owned());
            }
        }
    }
    sites.sort();
    sites.dedup();
    sites
}

#[test]
fn the_capability_boundary_holds_against_any_lint_relaxation() {
    let sites = command_sites_reported_by_clippy();

    // Non-vacuity FIRST.
    assert!(
        !sites.is_empty(),
        "the force-warn probe reported no `Command` anywhere; it did not run, and \
         a guard that scans nothing passes forever"
    );

    // examples/licenses.rs asks Cargo for the pinned package sources and target trees.
    // Asked of the compiler, so no `allow` of any shape can hide a site from it:
    // these ARE the places this crate can start a child process.
    assert_eq!(
        sorted(sites),
        sorted(vec![
            "examples/licenses.rs".to_owned(),
            "src/l3_services/install.rs".to_owned(),
            "src/l3_services/run.rs".to_owned(),
            "src/l1_platform/transport.rs".to_owned(),
            "src/l3_services/upgrade.rs".to_owned(),
            "tests/it/cli.rs".to_owned(),
            "tests/it/doors.rs".to_owned(),
            "tests/it/install.rs".to_owned(),
            "tests/it/migrate.rs".to_owned(),
            "tests/it/parity.rs".to_owned(),
            "tests/it/shape.rs".to_owned(),
        ]),
        "the set of places this crate can start a child process changed"
    );
}

/// `transport::run_git` is the FIXED-PROGRAM git leg of the one process door:
/// it chooses the binary (`git`) so a caller only chooses arguments.
#[test]
fn run_git_has_exactly_one_product_caller() {
    let holders = src_holders("run_git(");

    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(
        !holders.is_empty(),
        "the scan found no `run_git` anywhere in src/; it did not run"
    );
    assert_eq!(
        sorted(holders),
        sorted(vec![
            "src/l1_platform/git.rs".to_owned(),
            "src/l1_platform/transport.rs".to_owned()
        ]),
        "the git process leg gained (or lost) a product holder"
    );
}

/// `transport::run_ps` is the FIXED-PROGRAM `ps` leg of the one process door —
/// the watchdog's per-cycle process-table snapshot.
#[test]
fn run_ps_has_exactly_one_product_caller() {
    let holders = src_holders("run_ps(");

    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(
        !holders.is_empty(),
        "the scan found no `run_ps` anywhere in src/; it did not run"
    );
    assert_eq!(
        sorted(holders),
        sorted(vec![
            "src/l1_platform/procs.rs".to_owned(),
            "src/l1_platform/transport.rs".to_owned()
        ]),
        "the ps process leg gained (or lost) a product holder"
    );
}

/// The two reads of a live tool's working directory, each a product read by the
/// lead ruling of 2026-12-05 with ONE product caller, `autotrust::stands_in`:
/// tmux's `pane_current_path` and, on Linux, `/proc/<pid>/cwd`. `spawn.rs`
/// reads the first in its tests alone.
#[test]
fn a_live_tools_directory_is_read_for_the_trust_proof_alone() {
    assert_eq!(
        sorted(src_holders("proc_cwd(")),
        sorted(vec![
            "src/l1_platform/procs.rs".to_owned(),
            "src/l4_orchestration/autotrust.rs".to_owned(),
        ]),
        "the process directory read gained (or lost) a holder"
    );
    assert_eq!(
        sorted(src_holders("observe_pane_current_path(")),
        sorted(vec![
            "src/l1_platform/transport.rs".to_owned(),
            "src/l4_orchestration/autotrust.rs".to_owned(),
            "src/l4_orchestration/spawn.rs".to_owned(),
        ]),
        "the pane directory read gained (or lost) a holder"
    );
    let spawn = tree_text("src/l4_orchestration/spawn.rs");
    let tests = spawn.find("\nmod tests {").expect("spawn's test module");
    assert!(
        !spawn[..tests].contains("observe_pane_current_path("),
        "spawn's product code reads no pane directory"
    );
}

/// The board's streaming door lives at exactly ONE product site: the
/// transcript open in `src/l3_services/board.rs`, reused by every harness reader. A second
/// opener anywhere else is a review, not a diff.
#[test]
fn the_board_streaming_door_has_exactly_one_product_site() {
    let holders = src_holders("stream_transcript(");

    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(
        !holders.is_empty(),
        "the scan found no `stream_transcript` anywhere in src/; it did not run"
    );
    assert_eq!(
        holders,
        vec!["src/l3_services/board.rs".to_owned()],
        "the board streaming door gained (or lost) a product site"
    );

    // And the site opens exactly once: a second `File::open` in the same file
    // is the same bypass one file over.
    let board = tree_text("src/l3_services/board.rs");
    assert_eq!(
        board.matches("File::open").count(),
        1,
        "src/l3_services/board.rs opens more than once"
    );
}

/// `ae web`'s listener is the one product site that accepts connections:
/// `std::net::TcpListener::bind` is denied in `clippy.toml`, and its one allowed
/// site binds 127.0.0.1 in `src/l5_ui/web/server.rs`. The other holders bind a
/// loopback fixture inside their test modules. A second listener is a review.
#[test]
fn the_listener_door_has_exactly_one_product_site() {
    let holders = src_holders("TcpListener::bind(");

    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(
        !holders.is_empty(),
        "the scan found no `TcpListener::bind` anywhere in src/; it did not run"
    );
    assert_eq!(
        holders,
        sorted(vec![
            "src/l3_services/evidence/fetch/driver_tests.rs".to_owned(),
            "src/l3_services/go_usage.rs".to_owned(),
            // The Teams lifecycle binds only its cfg(test) loopback gateways.
            "src/l4_orchestration/teams_lifecycle/daemon/tests/reach_step.rs".to_owned(),
            "src/l4_orchestration/teams_lifecycle/tests/timers_halts_spec.rs".to_owned(),
            // The Teams gateway binds only its cfg(test) loopback fixtures.
            "src/l3_services/teams/decide/tests/fixture.rs".to_owned(),
            "src/l3_services/teams/outbound/tests/fixture.rs".to_owned(),
            "src/l3_services/teams/settings/tests.rs".to_owned(),
            "src/l3_services/teams/tests.rs".to_owned(),
            "src/l3_services/teams/worker/tests/fixture.rs".to_owned(),
            "src/l3_services/telegram.rs".to_owned(),
            "src/l3_services/upgrade.rs".to_owned(),
            "src/l5_ui/app/tests/apporch_web_spec.rs".to_owned(),
            "src/l5_ui/web/server.rs".to_owned(),
        ]),
        "the listener door gained (or lost) a site"
    );
    let server = tree_text("src/l5_ui/web/server.rs");
    assert_eq!(
        server.matches("TcpListener::bind(").count(),
        1,
        "src/l5_ui/web/server.rs binds more than once"
    );
    assert!(
        server.contains(r#"TcpListener::bind(("127.0.0.1", port))"#),
        "the one listener no longer binds 127.0.0.1 alone"
    );
}

/// `ae web`'s claim store has exactly two doors (lead ruling, S1c): one
/// `File::open` of a claim directory or its parent to fsync it, and one
/// `std::fs::read_dir` of the claim directory for the seven-day prune. Every
/// claim it reads goes through the store's readers; a third raw call there is
/// a review, not a diff.
#[test]
fn the_web_claim_store_has_exactly_its_two_doors() {
    let claim = tree_text("src/l5_ui/web/claim.rs");
    for (needle, count) in [
        ("File::open(", 1),
        ("read_dir(", 1),
        ("OpenOptions", 0),
        ("std::fs::read(", 0),
        ("read_to_string(", 0),
        ("a door:", 2),
    ] {
        assert_eq!(
            claim.matches(needle).count(),
            count,
            "src/l5_ui/web/claim.rs: {needle} is no longer its pinned count"
        );
    }
}

/// Keep auth storage behind one private-directory owner. This is a source pin;
/// the restart and corruption cases exercise the boundary through the binary.
#[test]
fn the_web_auth_store_has_one_private_directory_caller_and_no_raw_reads() {
    const STORE: &str = "src/l2_model/store/private.rs";
    const ENTRY: &str = "src/l5_ui/web.rs";
    const WEB: &str = "src/l5_ui/web/sessions.rs";

    let holders: Vec<_> = product_halves()
        .into_iter()
        .filter_map(|(path, code)| {
            let calls = code.matches("PrivateDir::open(").count();
            (calls != 0).then_some((path, calls))
        })
        .collect();
    assert_eq!(
        holders,
        [(ENTRY.to_owned(), 1)],
        "the web command enters the private-directory owner once"
    );
    for path in [STORE, WEB] {
        let source = tree_text(path);
        for method in [
            "File::open(",
            "std::fs::read(",
            "read_dir(",
            "read_to_string(",
            "symlink_metadata(",
            "a door:",
        ] {
            assert!(
                !source.contains(method),
                "{path} adds a raw read or a new door: {method}"
            );
        }
    }
}

/// The evidence store has exactly one door (#257 P2a): one `File::open` of `evidence/` or the
/// state root, as a directory, to fsync it before a GET. Its record goes through the store's
/// readers and its own publish; its GET is one leg in one file.
#[test]
fn the_evidence_store_has_exactly_its_directory_sync_door() {
    let store = tree_text("src/l3_services/evidence/store.rs");
    for (needle, count) in [
        ("File::open(", 1),
        ("read_dir(", 0),
        ("OpenOptions", 0),
        ("std::fs::read(", 0),
        ("read_to_string(", 0),
        ("a door:", 1),
        ("publish_private_steps(", 1),
    ] {
        assert_eq!(
            store.matches(needle).count(),
            count,
            "src/l3_services/evidence/store.rs: {needle} is no longer its pinned count"
        );
    }
    assert_eq!(
        src_holders("publish_private_steps("),
        sorted(vec![
            "src/l2_model/store.rs".to_owned(),
            "src/l3_services/evidence/store.rs".to_owned(),
        ]),
        "the staged publish gained (or lost) a holder"
    );
}

/// `transport::run_sysctl` is the FIXED-PROGRAM boot-time leg of the one
/// process door — and it takes no arguments at all, because there is exactly
/// one question ae asks `sysctl`.
#[test]
fn run_sysctl_has_exactly_one_product_caller() {
    let holders = src_holders("run_sysctl(");

    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(
        !holders.is_empty(),
        "the scan found no `run_sysctl` anywhere in src/; it did not run"
    );
    assert_eq!(
        sorted(holders),
        sorted(vec![
            "src/l1_platform/doors.rs".to_owned(),
            "src/l1_platform/transport.rs".to_owned()
        ]),
        "the sysctl process leg gained (or lost) a product holder"
    );
}

#[test]
fn claude_managed_policy_fixture_has_one_checkout_only_read_from_mic_start() {
    const DOORS: &str = "src/l1_platform/doors.rs";
    const PANEL: &str = "src/l5_ui/app/panel.rs";
    const ENV: &str = "AE_TEST_CLAUDE_MANAGED_DIR";
    const READ: &str = r#"std::env::var_os("AE_TEST_CLAUDE_MANAGED_DIR")"#;

    assert_eq!(src_holders(ENV), [DOORS]);
    assert_eq!(src_holders("claude_managed_test_root("), [DOORS, PANEL]);

    let doors = tree_text(DOORS);
    let read = &doors[body_of(doors, "fn claude_managed_test_root(")];
    assert_eq!(doors.matches(READ).count(), 1);
    assert!(read.contains("claude_managed_test_root_with(shape, ||"));
    assert!(read.contains(READ) && read.contains("reason = \"a door:"));

    let panel = structural(PANEL, tree_text(PANEL));
    let start = &panel[body_of(&panel, "fn mic_start(")];
    assert_eq!(
        panel.matches("claude_managed_test_root(").count(),
        1,
        "only a mic start can read the checkout fixture"
    );
    assert!(start.contains("claude_managed_test_root("));
    assert_eq!(
        start.matches("::capture_screen(").count(),
        1,
        "one synchronous styled preflight capture"
    );
    assert!(
        !start.contains("send_keys") && !start.contains("send_raw"),
        "the synchronous preflight must send no key"
    );
}

/// `transport::run_agy_quota`, the network-reaching agy leg, runs on demand only,
/// and its child's streams are never pipes that could block ae past a deadline.
#[test]
fn run_agy_quota_has_exactly_one_product_caller_and_no_pipe() {
    let holders = src_holders("run_agy_quota");
    // A scan that found nothing fails here too: the expected list is not empty.
    assert_eq!(
        sorted(holders),
        sorted(["src/l3_services/quota.rs", "src/l1_platform/transport.rs"]),
        "the agy process leg gained (or lost) a product holder"
    );
    let code = structural(
        "src/l1_platform/transport.rs",
        tree_text("src/l1_platform/transport.rs"),
    );
    let body = &code[body_of(&code, "fn spawn_until")];
    assert_eq!(
        body.matches("Stdio::null()").count(),
        2,
        "stdin and stderr are no longer both closed to the agy child"
    );
    assert!(
        !body.contains("piped") && !body.contains("inherit"),
        "the agy leg gained a pipe or an inherited stream"
    );
}

/// The queue door starts only a local app server, never a resumed conversation.
#[test]
fn one_codex_queue_door() {
    let path = "src/l1_platform/transport.rs";
    assert_eq!(
        sorted(src_holders("QueueServer::open(")),
        sorted(["src/l3_services/deliver/direct.rs"])
    );
    let raw = tree_text(path);
    assert!(raw.contains("command_for(program, &[\"app-server\"], &[], false)"));
}

/// Fleet needs a guard, a registered group leader, its exec and group signals.
/// All four use the transport constructor. The only external utility is kill.
#[test]
fn fleet_owns_four_process_legs() {
    let path = "src/l1_platform/transport/fleet.rs";
    let raw = tree_text(path);
    let code = structural(path, raw);
    assert_eq!(code.matches("command_for(").count(), 4);
    assert_eq!(raw.matches("\"/bin/kill\"").count(), 1);
    assert_eq!(code.matches(".process_group(0)").count(), 2);
}

/// Only the instance card border may reach the owner-selected GitHub CLI.
#[test]
fn the_cards_door_has_one_caller_and_clears_the_environment() {
    let path = "src/l1_platform/transport.rs";
    let client = "src/l3_services/cards/github.rs";
    assert_eq!(sorted(src_holders("run_cards_gh(")), sorted([path, client]));
    let code = structural(path, tree_text(path));
    let body = &code[body_of(&code, "fn run_cards_gh(")];
    for step in ["create_new(", "mode(", "spawn_until("] {
        assert!(body.contains(step), "missing {step}");
    }
    let runner = &code[body_of(&code, "fn spawn_until")];
    assert!(runner.contains("env_clear(") && runner.contains("current_dir("));
    let api = tree_text(client).split_whitespace().collect::<String>();
    assert!(api.contains("\"--hostname\",\"github.com\""));
}

/// `transport::run_tool_version` is the harness-version leg of the one process
/// door: it asks the program ONE fixed question, `--version`, through the
/// existing `spawn_until` (so the agy leg's no-pipe, deadline-bounded shape and
/// its `Stdio::null()` pin cover it) and gains no `Command` site of its own.
/// The caller is `run::record_version` alone, behind the `version_probe` knob.
#[test]
fn run_tool_version_has_exactly_one_product_caller_one_fixed_argument_and_no_command() {
    let holders = src_holders("run_tool_version(");
    // A scan that found nothing fails here too: the expected list is not empty.
    assert_eq!(
        sorted(holders),
        sorted(["src/l3_services/run.rs", "src/l1_platform/transport.rs"]),
        "the harness-version leg gained (or lost) a product holder"
    );
    let raw = tree_text("src/l1_platform/transport.rs");
    let code = structural("src/l1_platform/transport.rs", raw);
    let range = body_of(&code, "fn tool_version_with(");
    assert!(
        code[range.clone()].contains("spawn_until("),
        "the version leg no longer rides the one deadline-bounded spawn"
    );
    assert!(
        !code[range.clone()].contains("Command"),
        "the version leg grew a process site of its own"
    );
    // Literals are blanked in `code`, so the argument is read from the source.
    assert_eq!(
        raw[range].matches("&[\"--version\"]").count(),
        1,
        "the version leg asks something other than the one fixed `--version`"
    );
}

/// `transport::spawn_sidecar` is the dictation leg of the one process door
/// (lead grant ae-20261127T091101Z-7da93898): one tmux control client per
/// dictation, started by `Sidecar::attach` alone. Its stdin is the one pipe
/// ae writes commands to, its stdout one end of a socket pair ae can shut, and
/// its stderr is closed. Every read and every key of a dictation goes through
/// that client, so neither starts a process of its own; the hook preflight's
/// one bounded `spawn_until` is the only other child an attach starts.
#[test]
fn the_dictation_sidecar_has_one_starter_and_no_process_per_read_or_key() {
    // A scan that found nothing fails here too: the expected lists are not empty.
    assert_eq!(
        sorted(src_holders("spawn_sidecar(")),
        sorted([
            "src/l1_platform/transport.rs",
            "src/l1_platform/transport/sidecar.rs"
        ]),
        "the dictation process leg gained (or lost) a product holder"
    );
    assert_eq!(
        src_holders("Sidecar::attach("),
        ["src/l3_services/dictate/worker.rs"],
        "the dictation client gained (or lost) a starter"
    );
    let raw = tree_text("src/l1_platform/transport.rs");
    let code = structural("src/l1_platform/transport.rs", raw);
    let range = body_of(&code, "fn spawn_sidecar(");
    let body = &code[range.clone()];
    assert!(
        body.contains("command_for(") && body.contains("PROGRAM"),
        "the dictation leg no longer rides the one tmux command builder"
    );
    assert!(
        !body.contains("Command::new"),
        "the dictation leg grew a process site of its own"
    );
    assert_eq!(
        body.matches("Stdio::piped()").count(),
        1,
        "stdin alone is a pipe"
    );
    assert_eq!(body.matches("Stdio::null()").count(), 1, "stderr is closed");
    assert!(
        body.contains("UnixStream::pair()"),
        "stdout is no longer an end of a socket pair ae can shut"
    );
    // Literals are blanked in `code`, so the removed variables are read from the source.
    for variable in ["\"TMUX\"", "\"TMUX_PANE\""] {
        assert!(
            raw[range.clone()].contains(&format!(".env_remove({variable})")),
            "the dictation client inherits {variable}"
        );
    }
    let file = "src/l1_platform/transport/sidecar.rs";
    let sidecar = structural(file, tree_text(file));
    assert_eq!(
        sidecar.matches("spawn_sidecar(").count(),
        1,
        "an attach starts one client"
    );
    assert_eq!(
        sidecar.matches("spawn_until(").count(),
        1,
        "the hook preflight is the one other child of an attach"
    );
    for leg in [
        "fn send(",
        "fn reply(",
        "fn spaced(",
        "fn frame(",
        "fn next_event(",
    ] {
        let leg_body = &sidecar[body_of(&sidecar, leg)];
        assert!(
            !leg_body.contains("spawn") && !leg_body.contains("run("),
            "`{leg}` starts a process for a read or a key"
        );
    }
}

/// `transport::run_browser_opener` is the browser leg of the one process door:
/// only the app's web link starts an opener, and the program, the arguments and
/// the input it names are the ones that link's own proof built.
#[test]
fn run_browser_opener_has_exactly_one_product_caller() {
    let holders = src_holders("run_browser_opener(");
    assert!(!holders.is_empty(), "empty scan did not run");
    assert_eq!(
        sorted(holders),
        sorted([
            "src/l5_ui/web/local_link.rs",
            "src/l1_platform/transport.rs"
        ]),
        "the browser opener leg gained (or lost) a product holder"
    );
}

/// `transport::run_clipboard_image` is the FIXED-PROGRAM clipboard leg of
/// the one process door: it chooses the binary and every argument.
#[test]
fn run_clipboard_image_has_exactly_one_product_caller() {
    let holders = src_holders("run_clipboard_image(");
    // Control FIRST: a scan that matched nothing would pass this vacuously.
    assert!(!holders.is_empty(), "empty scan did not run");
    assert_eq!(
        sorted(holders),
        sorted(["src/l5_ui/clipboard.rs", "src/l1_platform/transport.rs"]),
        "the clipboard process leg gained (or lost) a product holder"
    );
}
/// The opencode leg captures through a SCRATCH FILE, never a pipe: the real
/// `opencode export` exits before its stdout pipe drains (measured on 1.18.31,
/// 2026-09-18: 131072 of 3949726 bytes arrived through a pipe, the whole
/// document through a file), so a pipe capture truncates the JSON document and
/// the board covers a whole conversation as unreadable. The guard is lexical on
/// purpose: no shell fixture can reproduce a runtime that abandons queued
/// output at exit, so the wiring itself is what is pinned.
#[test]
fn the_opencode_leg_captures_through_a_file_never_a_pipe() {
    let code = structural(
        "src/l1_platform/transport.rs",
        tree_text("src/l1_platform/transport.rs"),
    );
    let body = &code[body_of(&code, "fn run_opencode")];
    assert!(
        body.contains("CapturedToFile"),
        "the opencode leg lost its file capture"
    );
    assert!(
        !body.contains("Streams::Captured,"),
        "the opencode leg regressed to a pipe capture; opencode exits before its pipe drains"
    );
}

/// R3/R4: the BOOT-TIME proof is reachable from exactly the named operations,
/// through the one worker end and rename share — and from nowhere else.
///
/// `compact` and `stop` are destructive and irreversible, and they keep
/// `verify_session_absent`'s strict proof — a session is gone because the
/// server said so, never because a socket is missing and the arithmetic worked
/// out. `end` crosses the boot proof ONLY through
/// `lifecycle::end::boot_proved_stopped`. Its app may capture the proof for an
/// unreachable server on a stopped card, then carry `--assume-stopped`;
/// guarded execution requires that flag, frozen Unknown and fresh proof under
/// the lifecycle lock. Ordinary end's Positive arm also requires
/// `--assume-stopped`. `rename` crosses the same gate (it deletes no state, so
/// it needs no acknowledgement). This is the guard that a later refactor
/// cannot quietly wire the weaker evidence somewhere else.
#[test]
fn the_boot_time_proof_is_reachable_from_exactly_its_named_operations() {
    let holders = src_holders;

    // Control first, both ways: a needle that matches nothing passes forever,
    // and one that matches everything says nothing.
    for needle in [
        "classify_absence(",
        "probe_absence(",
        "boot_time(",
        "boot_proved_stopped(",
    ] {
        assert!(
            !holders(needle).is_empty(),
            "the scan found no `{needle}` anywhere in src/; it did not run"
        );
    }

    assert_eq!(
        sorted(holders("classify_absence(")),
        sorted(vec![
            // The listing, through its fleet discovery's `all_predate`.
            "src/l2_model/inventory.rs".to_owned(),
            // The ONE boot-proof gate `end` and `rename` share.
            "src/l4_orchestration/lifecycle/end.rs".to_owned(),
            // The resume, at `resume_absence`.
            "src/l4_orchestration/session_launch.rs".to_owned(),
            // Its own definition.
            "src/l2_model/tmux.rs".to_owned(),
            // Its unit table, in the module's test file.
            "src/l2_model/tmux/tests.rs".to_owned(),
        ]),
        "the boot-time verdict gained (or lost) a caller"
    );
    assert_eq!(
        sorted(holders("probe_absence(")),
        sorted(vec![
            // The shared gate.
            "src/l4_orchestration/lifecycle/end.rs".to_owned(),
            "src/l4_orchestration/session_launch.rs".to_owned(),
            "src/l1_platform/transport.rs".to_owned(),
        ]),
        "the raw absence probe gained (or lost) a caller"
    );
    assert_eq!(
        sorted(holders("boot_time(")),
        sorted(vec![
            // The doctor's own absence reading.
            "src/l5_ui/doctor.rs".to_owned(),
            // Its definition and its platform table.
            "src/l1_platform/doors.rs".to_owned(),
            // The fleet listing's discovery.
            "src/l3_services/fleet_read.rs".to_owned(),
            // The bridge guard: awake time adds up within one boot only.
            "src/l3_services/telegram/guard.rs".to_owned(),
            // The shared gate.
            "src/l4_orchestration/lifecycle/end.rs".to_owned(),
            "src/l4_orchestration/session_launch.rs".to_owned(),
        ]),
        "the boot time gained (or lost) a reader"
    );
    assert_eq!(
        sorted(holders("boot_proved_stopped(")),
        sorted(vec![
            // One definition: called by the Positive arm, stopped-card question
            // capture and guarded execution's under-lock reproof.
            "src/l4_orchestration/lifecycle/end.rs".to_owned(),
            // The rename preflight and its retry.
            "src/l4_orchestration/rename.rs".to_owned(),
        ]),
        "the shared boot-proof gate gained (or lost) a caller"
    );

    // The holder SET above says WHICH files may reach the proof; it cannot see
    // a second, ungated call inside one of them. `end.rs` and `rename.rs` are
    // EXPECTED to hold these primitives, so the COUNT is the guard: a later
    // refactor that adds another `classify_absence(` / `probe_absence(` /
    // `boot_time(` anywhere but the one shared composition goes RED here.
    let count_in = |file: &str, needle: &str| tree_text(file).matches(needle).count();
    for needle in ["classify_absence(", "boot_time("] {
        assert_eq!(
            count_in("src/l4_orchestration/lifecycle/end.rs", needle),
            1,
            "end.rs must compose `{needle}` exactly once, inside boot_proved_stopped"
        );
    }
    assert_eq!(
        count_in("src/l4_orchestration/lifecycle/end.rs", "probe_absence("),
        2,
        "end.rs may probe the absence only in boot_proved_stopped and in gone_words"
    );
    assert_eq!(
        count_in(
            "src/l4_orchestration/lifecycle/end.rs",
            "boot_proved_stopped("
        ),
        4,
        "end.rs must hold one definition and exactly three calls: the Positive arm, stopped-card question capture and guarded under-lock reproof"
    );
    assert_eq!(
        count_in("src/l4_orchestration/rename.rs", "boot_proved_stopped("),
        2,
        "rename.rs must call the shared gate from the preflight and the retry, and nowhere else"
    );

    // And the two verbs that still refuse on the strict proof alone.
    for (file, operation) in [
        ("src/l3_services/compact.rs", "compact"),
        ("src/l4_orchestration/lifecycle.rs", "stop"),
    ] {
        let code = tree_text(file);
        assert!(
            !code.contains("classify_absence(")
                && !code.contains("probe_absence(")
                && !code.contains("boot_time(")
                && !code.contains("boot_proved_stopped("),
            "{operation} ({file}) reached the boot-time proof; it must keep the strict one"
        );
    }
}

/// `gone_words` words a refusal. Its one effect on a selection: `stop all` (lifecycle.rs)
/// leaves out the sessions that are down since a restart, so it stops fewer, never more.
/// A new caller must show that it ends and removes nothing.
#[test]
fn the_words_of_a_missing_socket_keep_their_named_callers() {
    let count = |file: &str, needle: &str| tree_text(file).matches(needle).count();
    for (file, expected) in [
        ("src/l4_orchestration/lifecycle/end.rs", 3),
        ("src/l4_orchestration/lifecycle/bound.rs", 1),
        ("src/l4_orchestration/lifecycle.rs", 2),
    ] {
        assert_eq!(
            count(file, "gone_words("),
            expected,
            "{file}: gone_words gained (or lost) a caller"
        );
    }
    assert_eq!(
        count(
            "src/l4_orchestration/lifecycle.rs",
            "fn stop_all_names(root: &Path, err: &mut impl Write) -> io::Result<Vec<String>> {\n    let (gone, names): (Vec<_>, Vec<_>) = all_sessions(root).into_iter().partition(|name| {\n        end::gone_words("
        ),
        1,
        "only stop_all_names may leave a session out by gone_words"
    );
    assert_eq!(
        src_holders("gone_words(").len(),
        3,
        "gone_words gained a holder file"
    );
}

/// reviewer4's round-6 bypasses of this guard, from their tree, byte for byte.
const CFG_ATTR_EXEMPTION: &str = "#[cfg_attr(all(), allow(clippy::disallowed_types))]";

/// The second.
const EXPECT_EXEMPTION: &str =
    "#[expect(clippy::disallowed_types, reason = \"review exemption red proof\")]";

/// How many times `text` (the source of `file`) relaxes the disallowed-types
/// lint.
fn lint_relaxations(file: &str, text: &str) -> usize {
    // Assembled from halves so this file's own source does not contain the
    // needles.
    let relaxations = [
        concat!("allow(clippy::", "disallowed_types"),
        concat!("expect(clippy::", "disallowed_types"),
    ];
    let code = structural(file, text);
    let dense: String = code.split_whitespace().collect();
    relaxations
        .iter()
        .map(|needle| dense.matches(needle).count())
        .sum()
}

#[test]
fn the_exemption_counter_sees_the_forms_that_beat_its_last_version() {
    // Control first, as always: a counter that could never answer 1 would report
    // every door as absent.
    assert_eq!(
        lint_relaxations("fixture", "#[allow(clippy::disallowed_types)] fn door() {}"),
        1,
        "the counter cannot see a plain allow"
    );

    for (shape, exemption) in [
        ("cfg_attr", CFG_ATTR_EXEMPTION),
        ("expect", EXPECT_EXEMPTION),
    ] {
        assert_eq!(
            lint_relaxations("fixture", &format!("{exemption}\nfn door() {{}}")),
            1,
            "{shape}: the exemption that beat the last version is still invisible"
        );
    }

    // And prose is still not a door.
    assert_eq!(
        lint_relaxations(
            "fixture",
            "// a comment mentioning #[allow(clippy::disallowed_types)]\nfn f() {}"
        ),
        0,
        "a mention in a comment counted as a door"
    );
    assert_eq!(
        lint_relaxations(
            "fixture",
            "//! residual 4: a second #[expect(clippy::disallowed_types)] reopens it"
        ),
        0,
        "a mention in module docs counted as a door"
    );
}

#[test]
fn the_lint_relaxations_this_counter_can_see_are_the_expected_ones() {
    // The capability boundary is `clippy.toml`'s `disallowed-types`, which
    // resolves TYPES: UFCS, `as` aliases and re-imports are all the same type to
    // it. That is what makes it close the CLASS, where a filter over method
    // names closed one spelling of it.
    let mut inventory = Vec::new();
    for (file, text) in source_view::tree() {
        let count = lint_relaxations(file, text);
        if count > 0 {
            inventory.push((file.clone(), count));
        }
    }

    // Twenty relaxations over ten files, each for a job no library call can
    // do. The PRODUCT's five: `src/l1_platform/transport.rs`, because a tmux multiplexer
    // that cannot run tmux answers `unknown` about everything; `src/l3_services/run.rs`,
    // the pane's own `exec` of its tool; `src/l3_services/upgrade.rs` TWICE — `tar`, to
    // list and unpack the bundle it downloaded, and then the downloaded core's
    // own `_install`, because the migration chain a publish runs belongs to the
    // version being INSTALLED and not to the one doing the installing; and
    // `src/l3_services/install.rs`, which runs the digest-verified bundle core once to ask
    // which version it is, because the directory is named for that answer.
    //
    // The suite's fifteen: the parity harness's one, which must never judge a
    // lane; `cli.rs`'s six, which drive the PRODUCT binary (`ae`), make the
    // one special file safe std cannot (`mkfifo`, and an ungated open on it is
    // what the `-f` gates exist to refuse), start a helper AS its own name
    // (`helper_by_name`, since a helper's identity IS `argv[0]`), build a real
    // repo (`git_in`), run a written shim BY PATH (`helper`), and hold an
    // attached tmux client a watched-pane test can be refused by
    // (`tmux_attached_client`, since only a real process is listed);
    // `install.rs`'s four: an install being what a real process does to a real
    // `$HOME`, a SECOND publisher started while the first still runs, an
    // `upgrade` refusal being a real process's exit status, and the bootstrap,
    // which is `bash` over the repository's own `install` with `tar` packing
    // the fixture bundle its shimmed `curl` serves; `shape.rs`'s two,
    // which plant a COPY of the binary in a fixture version directory because
    // the fact under test is where the binary SITS; `migrate.rs`'s one, which
    // publishes into a real `$HOME` to prove that a real install repoints real
    // sessions; and this file's own, which has to run clippy in order to ask
    // clippy anything.
    //
    // A further entry is red. A relaxation this counter CANNOT see is not —
    // that is what the semantic guard above is for.
    assert_eq!(
        sorted(inventory),
        sorted(vec![
            ("src/l3_services/install.rs".to_owned(), 1),
            ("src/l3_services/run.rs".to_owned(), 1),
            ("src/l1_platform/transport.rs".to_owned(), 1),
            ("src/l3_services/upgrade.rs".to_owned(), 2),
            ("tests/it/cli.rs".to_owned(), 6),
            ("tests/it/doors.rs".to_owned(), 1),
            ("tests/it/install.rs".to_owned(), 4),
            ("tests/it/migrate.rs".to_owned(), 1),
            ("tests/it/parity.rs".to_owned(), 1),
            ("tests/it/shape.rs".to_owned(), 2),
        ]),
        "the enumerated lint relaxations changed"
    );

    // And the harness's one door is the pinned one, not somewhere else in the file.
    let code = harness_code();
    let wiring = body_of(&code, "mod raw");
    let token = concat!("clippy::", "disallowed_types");
    let at = code
        .find(token)
        .unwrap_or_else(|| panic!("the harness's door lost its `{token}` allow"));
    assert!(
        wiring.contains(&at),
        "the harness's door moved out of `mod raw`: {}",
        squashed(line_at(&code, at))
    );
}

#[test]
fn a_child_process_is_run_in_exactly_one_place_and_is_wrapped_there() {
    // DEFENCE IN DEPTH, and demoted deliberately. This filters three method
    // SPELLINGS, and a review walked past exactly that by writing
    // `std::process::Command::output(&mut command)` — semantically identical,
    // matching none of them. Adding `::output` to the list would have closed
    // that spelling, not the class.
    let code = harness_code();
    let wiring = body_of(&code, "mod raw");

    let mut sites = Vec::new();
    for spelling in [".output()", ".status()", ".spawn("] {
        let mut from = 0;
        while let Some(found) = code[from..].find(spelling) {
            let at = from + found;
            from = at + spelling.len();
            sites.push((spelling, at));
        }
    }

    assert_eq!(
        sites.len(),
        1,
        "a child is run in {} places in this harness; the wrapper only concentrates \
         the risk if it is the harness's only spawner: {:?}",
        sites.len(),
        sites.iter().map(|(how, _)| *how).collect::<Vec<&str>>()
    );
    assert!(
        wiring.contains(&sites[0].1),
        "the one call that runs a child is outside `mod raw`: {} — which is where \
         {RAW_STATUS_JUDGEMENT:?} put its own",
        squashed(line_at(&code, sites[0].1))
    );
}

/// The harness's own source — the file this guard protects — structural.
fn harness_code() -> String {
    structural("tests/it/parity.rs", tree_text("tests/it/parity.rs"))
}

/// The half-open byte range of the brace-delimited body that follows `header`.
fn body_of(code: &str, header: &str) -> Range<usize> {
    let sites = code.matches(header).count();
    assert_eq!(
        sites, 1,
        "`{header}` names {sites} sites in the harness; the exemption is one place, not a name"
    );
    let start = code
        .find(header)
        .unwrap_or_else(|| panic!("`{header}` is a site of this harness"));
    let open = start
        + code[start..]
            .find('{')
            .unwrap_or_else(|| panic!("`{header}` has a body"));
    let mut depth = 0usize;
    for (offset, byte) in code[open..].bytes().enumerate() {
        if byte == b'{' {
            depth += 1;
        } else if byte == b'}' {
            depth -= 1;
            if depth == 0 {
                return open..open + offset + 1;
            }
        }
    }
    panic!("`{header}`'s body never closes");
}

/// The line `at` falls on, so a violation can be read rather than counted.
fn line_at(code: &str, at: usize) -> &str {
    let start = code[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = code[at..].find('\n').map_or(code.len(), |index| at + index);
    &code[start..end]
}

/// Whitespace-collapsed and truncated, so a violation reads on one line.
fn squashed(chunk: &str) -> String {
    let text: String = chunk.split_whitespace().collect::<Vec<&str>>().join(" ");
    text.chars().take(96).collect()
}

/// Every `src/**.rs` production half, from the shared source view
/// ([`source_view::product`]): comments and every `#[cfg(test)]` item blanked
/// in place, files registered by test code alone left out, a file the view
/// cannot classify a failure naming `file:line`. Nothing is cut at a first
/// gate, so production after a test module is scanned too.
fn product_halves() -> Vec<(String, String)> {
    source_view::product()
        .files
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect()
}

#[test]
fn the_door_scan_reaches_app_registrations_and_leaves_test_only_files_out() {
    let halves = product_halves();
    let last = crate::phase2::last_ungated_app_registration();
    assert!(
        halves
            .iter()
            .any(|(name, code)| name == "src/l5_ui/app.rs" && code.lines().any(|line| line == last)),
        "the scan must reach {last:?} past app.rs's first gate"
    );
    assert!(
        halves
            .iter()
            .all(|(name, _)| name != "src/l5_ui/app/fleet_spec.rs"),
        "a registered test-only spec file is not product"
    );
    assert!(
        source_view::product()
            .test_only
            .iter()
            .any(|name| name == "src/l5_ui/app/fleet_spec.rs"),
        "and the view names it as test-only, rather than not finding it at all"
    );
}

/// The bodies of production functions, with braces inside literals ignored.
/// This is enough structure for the mutation guard below to associate a
/// direct filesystem operation with the session container that it targets.
fn function_bodies(code: &str) -> Vec<&str> {
    let blanked = structural("product half", code);
    let mut bodies = Vec::new();
    for (start, _) in blanked.match_indices("fn ") {
        let Some(open_offset) = blanked[start..].find('{') else {
            continue;
        };
        let open = start + open_offset;
        let mut depth = 0usize;
        for (offset, byte) in blanked[open..].bytes().enumerate() {
            if byte == b'{' {
                depth += 1;
            } else if byte == b'}' {
                depth -= 1;
                if depth == 0 {
                    bodies.push(&code[start..=open + offset]);
                    break;
                }
            }
        }
    }
    bodies
}

/// Find a direct mutation of a live event or memo container in one function.
/// This is a conservative lexical tripwire over known path/mutator spellings,
/// not a data-flow proof: a co-occurrence in one function is enough to reject
/// a likely direct writer, while aliases and unrelated paths can escape it.
fn direct_session_mutation(code: &str) -> Option<&str> {
    let targets = [
        "events_path()",
        "memo_path()",
        "store::EVENTS",
        "store::MEMO",
    ];
    let mutators = [
        "fs::write(",
        "File::create(",
        "OpenOptions::new(",
        "fs::rename(",
    ];
    function_bodies(code).into_iter().find(|body| {
        targets.iter().any(|target| body.contains(target))
            && mutators.iter().any(|mutator| body.contains(mutator))
    })
}

/// `src/l3_services/init.rs` owns ae's ONE exclusive publication — a temp under a nonce
/// only that call opened, fsynced, then hard-linked onto a name that must not
/// already exist — and every other product caller of it is NAMED here. The
/// caller list is ONE table: a file reaches the boundary only by appearing in
/// it with the exact spelling it must use, so the deny below and the per-caller
/// proof above can never drift apart into a silent exemption.
#[test]
fn init_owns_exclusive_publication_and_every_caller_of_it_is_named() {
    /// Each product file that may call the boundary, and the exact call it must
    /// make. The mode is part of the spelling: it is the published file's, and
    /// a caller that changed it would be publishing into someone else's store
    /// at the wrong permissions.
    const CALLERS: [(&str, &str, &str); 6] = [
        (
            "src/lib.rs",
            "crate::init::create_exclusive(path, contents.as_bytes(), 0o666)",
            "first-launch seeding must race through init's same exclusive writer and retain its umask-derived mode",
        ),
        // THE SECOND LEGITIMATE CALLER, and the reason it is not a second copy:
        // an account carry publishes a conversation file into a store ae does
        // not hold a lock on, so it needs exactly this operation — a temp under
        // a nonce that call opened, then a link that refuses an existing name —
        // and a duplicate of it would be a second no-clobber publication to get
        // wrong. Its mode is the store's, not the config's.
        (
            "src/l3_services/carry.rs",
            "crate::init::create_exclusive(path, bytes, 0o600)",
            "the carry's publication must be init's exclusive writer at the store's own mode",
        ),
        // THE THIRD LEGITIMATE CALLER: a stopped rename publishes its identity
        // witness into the managed work root it is about to move (git mode and
        // full mode only — local mode moves nothing and writes no witness), so
        // it needs exactly this operation, and a duplicate would be a second
        // no-clobber publication to get wrong. 0o644 is the plain-file mode:
        // the witness is not secret (its UUID also sits in the intent).
        (
            "src/l4_orchestration/rename.rs",
            "crate::init::create_exclusive(&path, witness_bytes(nonce).as_bytes(), 0o644)",
            "the witness publication must be init's exclusive writer at plain-file mode",
        ),
        (
            "src/l5_ui/clipboard.rs",
            "crate::init::create_exclusive(&path, &bytes, 0o600)",
            "the clipboard image publication must be init's exclusive writer at the store's own mode",
        ),
        // `ae web`'s durable claim of one draft id: it must appear whole and
        // only if no claim holds the name, or a retry could carry twice.
        (
            "src/l5_ui/web/claim.rs",
            "crate::init::create_exclusive(&self.dir.join(name), encode(claim).as_bytes(), 0o600)",
            "the web claim must be init's exclusive writer at the store's own mode",
        ),
        (
            "src/l5_ui/login_start.rs",
            "crate::init::create_exclusive(&file, text.as_bytes(), 0o600)",
            "a new login agent must never replace a file that arrived during publication",
        ),
    ];

    let halves = product_halves();
    let half = |wanted: &str| {
        halves
            .iter()
            .find(|(name, _)| name == wanted)
            .map_or_else(|| panic!("{wanted} was not scanned"), |(_, code)| code)
    };
    let init = half("src/l3_services/init.rs");
    assert!(
        init.contains(".create_new(true)"),
        "init's staging writer must retain O_EXCL"
    );
    assert!(
        init.contains("file.write_all(bytes).and_then(|()| file.sync_all())")
            && init.contains("fs::hard_link(&temp, path)")
            && init.contains("let _ = fs::remove_file(&temp)"),
        "exclusive publication must fsync a temp, hard-link without clobbering, then unlink the temp"
    );
    assert!(
        init.contains("fs::rename(&temp, path)"),
        "forced config replacement must stay atomic rename"
    );
    for (name, call, why) in CALLERS {
        assert!(half(name).contains(call), "{why}");
    }
    for (name, code) in &halves {
        if name == "src/l3_services/init.rs" || CALLERS.iter().any(|(caller, _, _)| caller == name)
        {
            continue;
        }
        assert!(
            !code.contains("create_exclusive("),
            "{name} gained a caller of init's exclusive-publication boundary"
        );
    }
}

/// DEBT, not design: production tool decisions outside `src/l2_model/tool.rs` that this
/// guard first saw once its cut reached past `quota.rs:45`. A row is keyed by
/// file, needle and EXACT count, never a file skip: an extra branch fails, and
/// so does a removed branch whose row stays. Slice `toolrows` moves each
/// branch into an adapter row and deletes its row here.
const TOOL_BRANCH_DEBT: [(&str, &str, usize); 3] = [
    // `model_family` and its family helper: model-scoped quota windows are
    // Claude-only today (slice toolrows).
    ("src/l3_services/quota.rs", "ToolKind::Claude", 2),
    // The agy quota leg: the spoken-groups filter and the home-inheriting
    // leg (slice toolrows).
    ("src/l3_services/quota.rs", "ToolKind::Agy", 2),
    // Muse quota leg debt (slice toolrows), seven distinct decisions:
    // muse_home: select the opted-in scope's config home.
    // muse_legs: select scopes the Muse leg may speak for.
    // replace_muse: replace placeholders for the scopes that leg spoke for.
    // configured_scopes_with: attach unusable-config notes only to Muse scopes.
    // absorb_resolved (asks): admit the paid leg only when Muse is opted in.
    // absorb_resolved (identity): use the config home as the keychain account identity.
    // leg_hint: show a Muse hint only after its leg spoke.
    ("src/l3_services/quota.rs", "ToolKind::Muse", 7),
];

/// Contiguous `ToolKind::UppercaseFirst` tokens, without an enum vocabulary
/// that could omit a current or future variant. Lowercase associated functions
/// are not variant decisions; the full token keeps variant prefixes distinct.
fn tool_variant_tokens(code: &str) -> impl Iterator<Item = &str> {
    code.match_indices("ToolKind::").filter_map(|(at, prefix)| {
        if code[..at]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
        {
            return None;
        }
        let rest = &code[at + prefix.len()..];
        if !rest.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            return None;
        }
        let len = rest
            .find(|ch: char| !ch.is_alphanumeric() && ch != '_')
            .unwrap_or(rest.len());
        Some(&code[at..at + prefix.len() + len])
    })
}

#[test]
fn tool_variant_tokens_follow_spelling_not_the_current_enum() {
    assert_eq!(
        tool_variant_tokens(
            "ToolKind::Muse ToolKind::MuseExtra crate::tool::ToolKind::Zeta \
             ToolKind::from_binary_name ToolKind::from_known_binary_name \
             OtherToolKind::Muse ToolKind::"
        )
        .collect::<Vec<_>>(),
        ["ToolKind::Muse", "ToolKind::MuseExtra", "ToolKind::Zeta"]
    );
}

/// Lexical tripwire for direct, uppercase-first `ToolKind::Variant` spellings
/// in each production half (the view `source_view` owns: every `#[cfg(test)]`
/// item and comment blanked in place, files registered by test code alone left
/// out, production after a test module still scanned), less the exact-count
/// `TOOL_BRANCH_DEBT` rows. Aliases, glob-imported variants, indirect decisions
/// and strings are outside what this source-text check can prove; it does not
/// establish semantic ownership.
#[test]
fn per_tool_branches_live_only_in_the_adapter_rows() {
    let halves = product_halves();
    let adapter = halves
        .iter()
        .find(|(name, _)| name == "src/l2_model/tool.rs")
        .map_or_else(
            || panic!("the adapter source was not scanned"),
            |(_, code)| code,
        );
    assert!(
        tool_variant_tokens(adapter).next().is_some(),
        "src/l2_model/tool.rs has no ToolKind variant tokens in its production view; \
         verify the view and adapter spelling"
    );
    let needles: BTreeSet<_> = halves
        .iter()
        .flat_map(|(_, code)| tool_variant_tokens(code))
        // Retain debt needles even if their last source occurrence disappears.
        .chain(TOOL_BRANCH_DEBT.iter().map(|(_, needle, _)| *needle))
        .collect();
    for (file, _, _) in TOOL_BRANCH_DEBT {
        assert!(
            halves.iter().any(|(name, _)| name == file),
            "debt row names {file}, which was not scanned"
        );
    }
    for needle in needles {
        for (name, code) in &halves {
            if name == "src/l2_model/tool.rs" {
                continue;
            }
            let owed = TOOL_BRANCH_DEBT
                .iter()
                .find(|(file, debt, _)| file == name && *debt == needle)
                .map_or(0, |row| row.2);
            assert_eq!(
                tool_variant_tokens(code)
                    .filter(|token| *token == needle)
                    .count(),
                owed,
                "{name} branches on {needle} other than its {owed} debt row(s); \
                 production tool decisions belong in src/l2_model/tool.rs"
            );
        }
    }
}

#[test]
fn a_live_session_file_is_named_in_exactly_one_place() {
    // A second spelling of `events.jsonl` or `memo.tsv` is how a reader and a
    // writer end up on two different files, and a hand-appended `.lock` is how
    // one mutual exclusion becomes two. `src/l2_model/store.rs` owns both names and
    // derives every lock from them, so a production line anywhere else that
    // writes one out is the drift this guard exists to catch. The literals are
    // unterminated on purpose: `"events.jsonl.lock"` is caught by the same
    // check as `"events.jsonl"`. Fixtures are not production — the scan is
    // shown each file with its `#[cfg(test)]` items blanked.
    for (name, code) in product_halves() {
        // `src/l2_model/archive/store.rs` names an ARCHIVE's members. They coincide with
        // the live names today and are deliberately independent: an archive is
        // immutable, so renaming a live file must not rename what is published.
        if name == "src/l2_model/store.rs" || name == "src/l2_model/archive/store.rs" {
            continue;
        }
        // The file and its lock, exactly. A DERIVED sibling built from the
        // name (`session_launch`'s `events.jsonl.trim.<pid>` staging file) is
        // not a second spelling of either, and is not what drifts.
        for literal in [
            "\"events.jsonl\"",
            "\"events.jsonl.lock\"",
            "\"memo.tsv\"",
            "\"memo.tsv.lock\"",
            "\"meta.lock\"",
        ] {
            // Grok names a file of its own conversation like ae's journal. ae only reads it there.
            let grok = name == "src/l3_services/board/filestate/grok.rs";
            let own = usize::from(grok && literal == "\"events.jsonl\"");
            assert!(
                code.matches(literal).count() == own,
                "{name} spells {literal} itself; a live session file is named in src/l2_model/store.rs"
            );
        }
        let occurrences = session_meta_spellings(&name, &code);
        let config_key = usize::from(name == "src/l4_orchestration/session_launch/preflight.rs");
        assert_eq!(
            occurrences, config_key,
            "{name} has {occurrences} non-catalog \"meta\" spelling(s); the file is named in \
             src/l2_model/store.rs and an archive's copy of it in src/l2_model/archive/store.rs"
        );
    }
}

const CATALOG_SNAPSHOT: &str = "src/l2_model/catalog/snapshot.rs";

fn session_meta_spellings(name: &str, code: &str) -> usize {
    // Raw literals can reach path joins through arrays and variables. Exempt
    // only the two fields that use the native provider namespace as data.
    let occurrences = code.matches("\"meta\"").count();
    if name != CATALOG_SNAPSHOT {
        return occurrences;
    }
    let catalog_fields = code
        .lines()
        .map(str::trim_start)
        .filter(|line| {
            line.starts_with("Model { kind: Kind::Native, namespace: \"meta\", id: ")
                || (line.starts_with("Model { kind: Kind::Route, namespace: ")
                    && line.contains(", canonical: Some((\"meta\", "))
        })
        .count();
    occurrences - catalog_fields
}

#[test]
fn catalog_namespace_literals_do_not_exempt_a_session_file_path() {
    let fields = r#"
        Model { kind: Kind::Native, namespace: "meta", id: "spark", lab: Some("Meta"), canonical: None },
        Model { kind: Kind::Route, namespace: "opencode-go", id: "spark", lab: Some("Meta"), canonical: Some(("meta", "spark")) },
    "#;
    assert_eq!(session_meta_spellings(CATALOG_SNAPSHOT, fields), 0);
    let with_path = format!("{fields}\nstore.join(\"meta\");");
    assert_eq!(session_meta_spellings(CATALOG_SNAPSHOT, &with_path), 1);
    assert_eq!(session_meta_spellings("src/l2_model/profile.rs", fields), 2);
}

#[test]
fn known_session_file_mutations_stay_with_the_store() {
    // What `src/l3_services/telegram.rs`'s cursor proof rests on, checked rather than
    // asserted in prose: the locked append primitive is private, and the
    // retention rename is owned by the store. This conservative lexical
    // tripwire catches known direct write/rename forms before they can drift
    // outside that facade; it is not a complete data-flow analysis.
    // Controls FIRST: prove the tripwire catches both direct mutations before
    // asking it about the production tree. A planted line must make this test
    // red.
    for planted in [
        "fn planted(dir: &Path) { std::fs::write(crate::store::open(dir).events_path(), b\"\"); }",
        "fn planted(dir: &Path) { std::fs::rename(temp, crate::store::open(dir).events_path()).ok(); }",
    ] {
        assert!(
            direct_session_mutation(planted).is_some(),
            "the direct session mutation control was not detected"
        );
    }
    for (name, code) in product_halves() {
        if name == "src/l2_model/store.rs" || name == "src/l2_model/archive/store.rs" {
            continue;
        }
        assert!(
            direct_session_mutation(&code).is_none(),
            "{name} mutates a session container directly; use SessionStore"
        );
        assert!(
            !code.contains("append_locked"),
            "{name} reaches the locked-append primitive directly; \
             every known session-file mutation goes through SessionStore"
        );
    }
}

fn duplicate_project_key_shape(code: &str) -> Option<&'static str> {
    [
        "== '/' { '-'",
        ".replace('/', \"-\")",
        ".replace(\"/\", \"-\")",
        "repeat_n('-'",
    ]
    .into_iter()
    .find(|shape| code.contains(*shape))
    .or_else(|| {
        code.lines()
            .any(|line| line.contains("is_ascii_alphanumeric") && line.contains("else { '-' }"))
            .then_some("is_ascii_alphanumeric ... else { '-' }")
    })
    .or_else(|| {
        // UTF-16 width is also used for ordinary text sizing. Require the
        // alphanumeric-to-hyphen mapping in the same function.
        (code.contains(".len_utf16()")
            && function_bodies(code).into_iter().any(|body| {
                body.contains(".len_utf16()")
                    && body.contains("is_ascii_alphanumeric")
                    && body.contains("'-'")
            }))
        .then_some("len_utf16 with alphanumeric-to-hyphen mapping")
    })
}

#[test]
fn claude_project_key_guard_ignores_standalone_utf16_sizing() {
    let code = r"
        fn message_units(text: &str) -> usize {
            text.chars().map(|ch| ch.len_utf16()).sum()
        }
    ";
    assert_eq!(duplicate_project_key_shape(code), None);
}

#[test]
fn claude_project_key_guard_detects_duplicate_normalization() {
    let code = r"
        fn duplicate_key(work_dir: &Path) -> String {
            let mut key = String::new();
            for ch in work_dir.display().to_string().chars() {
                if ch.is_ascii_alphanumeric() {
                    key.push(ch);
                } else {
                    key.extend(std::iter::repeat_n('-', ch.len_utf16()));
                }
            }
            key
        }
    ";
    assert!(duplicate_project_key_shape(code).is_some());

    // The same mapping can emit one hyphen per UTF-16 unit without repeat_n.
    let with_loop = r"
        fn duplicate_key(work_dir: &Path) -> String {
            let mut key = String::new();
            for ch in work_dir.display().to_string().chars() {
                if ch.is_ascii_alphanumeric() {
                    key.push(ch);
                } else {
                    for _ in 0..ch.len_utf16() {
                        key.push('-');
                    }
                }
            }
            key
        }
    ";
    assert!(duplicate_project_key_shape(with_loop).is_some());
}

#[test]
fn the_claude_project_key_is_spelled_in_src_carry_alone() {
    // ONE OWNER of claude's project-folder rule: `carry::project_key`. The
    // resume probe, the rename preflight and the account carry all call it, so
    // a copy lands exactly where claude wrote the transcript and the probe
    // looks. `run::resumable` once spelled the rule inline — with only `/` as
    // `-`, which no claude folder ever matches for a dotted work dir — so the
    // guard is: nothing outside the owner flattens a path into a key, and the
    // probe is a CALLER. A TRIPWIRE over known shapes, not a proof: the ones
    // that have actually appeared plus the owner's own body, so a copy of it
    // is named too. UTF-16 sizing alone is not a path-key shape. The behaviour
    // itself is pinned by the owner's unit tests.
    let halves = product_halves();
    let probe = halves
        .iter()
        .find(|(name, _)| name == "src/l3_services/run.rs")
        .map_or("", |(_, code)| code.as_str());
    assert!(
        probe.contains("crate::carry::project_key("),
        "src/l3_services/run.rs::resumable must call ae::carry::project_key, the one owner of claude's \
         project-folder rule"
    );
    for (name, code) in halves {
        if name == "src/l3_services/carry.rs" {
            continue;
        }
        let shape = duplicate_project_key_shape(&code);
        assert!(
            shape.is_none(),
            "{name} spells the claude project key itself ({shape:?}); call ae::carry::project_key"
        );
    }
}

#[test]
fn open_popup_and_run_shell_line_have_only_their_named_product_caller_and_pure_shell_module() {
    let halves = product_halves();
    for (leg, expected) in [
        (
            "open_popup(",
            &["src/l5_ui/console/term.rs", "src/l1_platform/transport.rs"][..],
        ),
        (
            "run_shell_line(",
            &["src/l5_ui/console/term.rs", "src/l1_platform/transport.rs"][..],
        ),
    ] {
        let callers: Vec<&str> = halves
            .iter()
            .filter(|(_, code)| code.contains(leg))
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            sorted(callers),
            sorted(expected.iter().copied()),
            "{leg} product callers"
        );
    }
    let shell = halves
        .iter()
        .find(|(name, _)| name == "src/l5_ui/console/shell.rs")
        .map_or_else(
            || panic!("src/l5_ui/console/shell.rs was not scanned"),
            |(_, code)| code,
        );
    for forbidden in ["transport", "doors", "lifecycle", "std::fs", "std::process"] {
        assert!(
            !shell.contains(forbidden),
            "src/l5_ui/console/shell.rs must stay pure, found {forbidden}"
        );
    }
    let term = halves
        .iter()
        .find(|(name, _)| name == "src/l5_ui/console/term.rs")
        .map_or_else(
            || panic!("src/l5_ui/console/term.rs was not scanned"),
            |(_, code)| code,
        );
    let shell_fn = &term[body_of(term, "fn shell(")];
    for writer in [
        "append_event",
        "append_memo",
        "publish_console_draft",
        "submit_ask",
        "admit_ask",
        "Carry",
        "recovery",
        "messages",
    ] {
        assert!(
            !shell_fn.contains(writer),
            "src/l5_ui/console/term.rs::shell must never record or send ! lines, found {writer}"
        );
    }
}
/// `clippy.toml`'s two deny lists as `(path, reason)` pairs, in file order. A
/// bare `"path",` entry has no reason and reads as `(path, None)`; a comment
/// line is not an entry. The text, not clippy, is asked, because clippy accepts
/// a bare path and the invariant is about what the error TELLS an agent.
fn deny_entries(config: &str) -> Vec<(String, Option<String>)> {
    let mut entries = Vec::new();
    let mut inside = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with("disallowed-types = [") || line.starts_with("disallowed-methods = [") {
            // A list opened and closed on one line holds bare paths by construction:
            // no reason fits beside them, so each reads as an entry without one.
            if line.ends_with(']') {
                let items = line.split_once('[').map_or("", |(_, rest)| rest);
                entries.extend(
                    items
                        .split('"')
                        .skip(1)
                        .step_by(2)
                        .map(|path| (path.to_owned(), None)),
                );
            } else {
                inside = true;
            }
        } else if line == "]" {
            inside = false;
        } else if inside && !line.starts_with('#') && !line.is_empty() {
            let quoted = |after: &str| {
                line.split_once(after)
                    .and_then(|(_, rest)| rest.split_once('"'))
                    .map(|(value, _)| value.to_owned())
            };
            if line.starts_with('{') {
                let path = quoted("path = \"").unwrap_or_default();
                let reason = line
                    .split_once("reason = \"")
                    .and_then(|(_, rest)| rest.rsplit_once('"'))
                    .map(|(value, _)| value.to_owned());
                entries.push((path, reason));
            } else {
                entries.push((
                    line.trim_end_matches(',').trim_matches('"').to_owned(),
                    None,
                ));
            }
        }
    }
    entries
}

/// What a reason cites, as written: the `src/*.rs` words, and the `module::function` words.
fn citations(reason: &str) -> (Vec<String>, Vec<String>) {
    let words = reason.split(|c: char| !(c.is_alphanumeric() || "_:/.".contains(c)));
    let mut files = Vec::new();
    let mut doors = Vec::new();
    for word in words {
        let word = word.trim_matches(|c| c == ':' || c == '.');
        if word.starts_with("src/") && Path::new(word).extension().is_some_and(|ext| ext == "rs") {
            files.push(word.to_owned());
        } else if word.contains("::") {
            doors.push(word.to_owned());
        }
    }
    (files, doors)
}

/// What a reason cites, resolved: the cited `src/` files, and each door as `(file, function)`.
type Claims = (Vec<String>, Vec<(String, String)>);

/// What a reason names that must exist, checked against `files` (`(path, raw text)`): every
/// cited `src/` file exists, and every `module::function` door resolves through the ungated
/// registrations from src/lib.rs (a root alias such as `pub use l0_base::json;` included) to
/// one file whose production view declares the function at its top level. The doors come back
/// as `(file, function)`. `Err` names the first citation that does not hold: an unresolved,
/// ambiguous or test-only token is never a dropped claim.
fn door_claims_in(reason: &str, files: &[(String, String)]) -> Result<Claims, String> {
    let (cited, words) = citations(reason);
    for file in &cited {
        if !files.iter().any(|(name, _)| name == file) {
            return Err(format!("the reason cites {file}, which does not exist"));
        }
    }
    let mut doors = Vec::new();
    for word in &words {
        let segments: Vec<&str> = word.split("::").collect();
        let Some((function, module)) = segments
            .split_last()
            .filter(|(_, module)| !module.is_empty() && segments.iter().all(|s| !s.is_empty()))
        else {
            return Err(format!(
                "the reason cites `{word}`, which is no `module::function` path"
            ));
        };
        let file = layers::module_file(files, module)
            .map_err(|why| format!("the reason cites `{word}`: {why}"))?;
        let text = files
            .iter()
            .find(|(name, _)| *name == file)
            .map_or("", |(_, text)| text.as_str());
        let declared = layers::declares_function(&file, text, function)
            .map_err(|why| format!("the reason cites `{word}`: {why}"))?;
        if !declared {
            return Err(format!(
                "the reason cites `{word}`, but {file} declares no production function \
                 `{function}` at its top level"
            ));
        }
        doors.push((file, (*function).to_owned()));
    }
    Ok((cited, doors))
}

#[test]
fn every_denied_entry_names_the_door_to_use_instead() {
    let config = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("clippy.toml"))
        .unwrap_or_else(|why| panic!("clippy.toml must be readable: {why}"));
    let entries = deny_entries(&config);
    assert!(
        entries.len() >= 20,
        "the deny lists were not found in clippy.toml: {entries:?}"
    );
    let mut cited = 0_usize;
    for (path, reason) in &entries {
        let Some(reason) = reason else {
            panic!(
                "`{path}` has no reason: write `{{ path = \"...\", reason = \"...\" }}` on its own line, naming the door to use"
            );
        };
        // Clippy prints the reason on the error line: one screenful, not a paragraph.
        assert!(
            (20..=100).contains(&reason.len()),
            "`{path}` reason must be 20..=100 chars, one line: {reason:?}"
        );
        // A reason that names a door that moved is worse than none.
        let (files, doors) = door_claims_in(reason, source_view::tree())
            .unwrap_or_else(|why| panic!("`{path}`: {why}"));
        assert!(
            !files.is_empty() || !doors.is_empty(),
            "`{path}` reason names no door (a `src/<file>.rs` or `module::function`): {reason:?}"
        );
        cited += doors.len();
    }
    assert!(
        cited > 0,
        "no entry cites a module door: the check read nothing"
    );
}

#[test]
fn the_deny_list_reader_sees_a_bare_path_and_a_reasonless_table() {
    let config = "disallowed-types = [\n  # a comment\n  \"std::bare\",\n  { path = \"std::tabled\" },\n  { path = \"std::good\", reason = \"use store::read_source\" },\n]\nallow-unwrap-in-tests = true\n";
    assert_eq!(
        deny_entries(config),
        vec![
            ("std::bare".to_owned(), None),
            ("std::tabled".to_owned(), None),
            (
                "std::good".to_owned(),
                Some("use store::read_source".to_owned())
            ),
        ]
    );
    // The one-line list is how the type deny stood before it carried a reason.
    assert_eq!(
        deny_entries("disallowed-types = [\"std::process::Command\"]\n"),
        vec![("std::process::Command".to_owned(), None)]
    );
    // The real tree, so a move rewrites the cited paths and the tree alike.
    let (files, doors) = door_claims_in(
        "run via src/l1_platform/transport.rs run_* leg; store::read_capped (x)",
        source_view::tree(),
    )
    .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(files, vec!["src/l1_platform/transport.rs".to_owned()]);
    assert_eq!(
        doors,
        vec![("src/l2_model/store.rs".to_owned(), "read_capped".to_owned())]
    );
}

#[test]
fn p0_review_a_door_citation_never_resolves_to_test_only_code() {
    // Review r1 (layout-nav): a gated nested module and a gated function in a production file
    // are no doors. Paths are assembled from pieces.
    let tree: Vec<(String, String)> = [
        ("lib", "pub mod store;\n"),
        (
            "store",
            "#[cfg(test)]\nmod fallback;\n#[cfg(test)]\nfn helper() {}\npub fn read_capped() {}\n",
        ),
        ("store/fallback", "pub fn invoke() {}\n"),
    ]
    .into_iter()
    .map(|(module, text)| (format!("{}/{module}.rs", "src"), text.to_owned()))
    .collect();
    for (word, reason) in [
        ("store::fallback::invoke", "use store::fallback::invoke"),
        ("store::helper", "use store::helper"),
    ] {
        let refused = door_claims_in(reason, &tree);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains(word)),
            "{word} names test-only code, yet: {refused:?}"
        );
    }
    let (_, doors) =
        door_claims_in("use store::read_capped", &tree).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(doors, vec![(tree[1].0.clone(), "read_capped".to_owned())]);
}

#[test]
fn p0_review_a_door_citation_never_resolves_through_a_test_only_root_alias() {
    // Review r2 (layout-nav): the root alias is the only gated item. The name `test_store`
    // exists only in test builds, so a citation through it names no production door.
    let tree: Vec<(String, String)> = [
        (
            "lib",
            "pub mod store;\n#[cfg(test)]\npub use store as test_store;\n",
        ),
        ("store", "pub fn read_capped() {}\n"),
    ]
    .into_iter()
    .map(|(module, text)| (format!("{}/{module}.rs", "src"), text.to_owned()))
    .collect();
    let refused = door_claims_in("use test_store::read_capped", &tree);
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("test_store")),
        "test_store exists only in test builds, yet: {refused:?}"
    );
    // Control: the same tree, cited through the production name.
    let (_, doors) =
        door_claims_in("use store::read_capped", &tree).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(doors, vec![(tree[1].0.clone(), "read_capped".to_owned())]);
}

#[test]
fn p0_review_a_door_citation_resolves_through_a_qualified_or_raw_root_alias() {
    // Review r3 (layout-nav): `self::`, `crate::` and raw identifiers in a same-name root
    // alias name the same module as the plain spelling, so the citation resolves.
    for alias in [
        "pub use self::l5_ui::console;",
        "pub use crate::l5_ui::console;",
        "pub use r#l5_ui::r#console;",
    ] {
        let lib = format!("mod l5_ui;\n{alias}\n");
        let tree: Vec<(String, String)> = [
            ("lib", lib.as_str()),
            ("l5_ui", "pub mod console;\n"),
            ("l5_ui/console", "pub fn shown() {}\n"),
        ]
        .into_iter()
        .map(|(module, text)| (format!("{}/{module}.rs", "src"), text.to_owned()))
        .collect();
        let (_, doors) = door_claims_in("use console::shown", &tree)
            .unwrap_or_else(|why| panic!("{alias}: {why}"));
        assert_eq!(
            doors,
            vec![(tree[2].0.clone(), "shown".to_owned())],
            "{alias}"
        );
    }
}

// Contract/reference owners, index, and startup budget share this door's reads.
#[path = "doors/contract_spec.rs"]
mod contract_spec;

// The layer ratchet: a production file names no higher layer than its own except
// where the allow-list pins the spelling, and the pins may only shrink.
#[path = "doors/layers.rs"]
mod layers;
#[path = "doors/layers_allow.rs"]
mod layers_allow;
#[path = "doors/layers_spec.rs"]
mod layers_spec;
// The layer map in the contract reference lists the modules declared by the layer files.
#[path = "doors/layers_map.rs"]
mod layers_map;
// The frozen P0 folder and ownership cases call the entry point the real-tree guard uses.
#[path = "doors/layers_folder_spec.rs"]
mod layers_folder_spec;
// The frozen P7 cases: the ratchet keys on folders and the layer files' declarations.
#[path = "doors/layers_p7_spec.rs"]
mod layers_p7_spec;

// Frozen P0 cases. Install this block in tests/it/doors.rs.
#[cfg(test)]
mod p0_door_claims_spec {
    use super::door_claims_in;

    fn source(module: &str) -> String {
        const SOURCE: &str = "src";
        format!("{SOURCE}/{module}.rs")
    }

    fn fixture() -> Vec<(String, String)> {
        [
            ("lib", "pub mod run; pub mod app;"),
            ("run", "pub fn invoke() {}"),
            ("app", "pub mod run;"),
            ("app/run", "pub fn invoke() {}"),
        ]
        .into_iter()
        .map(|(module, text)| (source(module), text.to_owned()))
        .collect()
    }

    #[test]
    fn p0_control_a_valid_citation_cannot_hide_an_unresolved_one() {
        // This control also passes on the P0 parent.
        let got = door_claims_in("use run::invoke or missing::absent", &fixture());
        let Err(finding) = got else {
            panic!("the unresolved citation was ignored: {got:?}");
        };
        assert!(
            finding.contains("missing") && finding.contains("absent"),
            "the finding must identify the unresolved citation: {finding}"
        );
    }

    #[test]
    fn p0_uses_the_complete_registered_module_path_when_basenames_collide() {
        let got = door_claims_in("use run::invoke or app::run::invoke", &fixture())
            .unwrap_or_else(|reason| panic!("both registered citations must resolve: {reason}"));
        assert_eq!(
            got,
            (
                Vec::new(),
                vec![
                    (source("run"), "invoke".to_owned()),
                    (source("app/run"), "invoke".to_owned()),
                ],
            )
        );
    }

    #[test]
    fn p0_resolves_a_door_citation_through_a_foldered_root_alias() {
        let files: Vec<_> = [
            ("lib", "mod l0_base; pub use l0_base::json;"),
            ("l0_base", "pub mod json;"),
            ("l0_base/json", "pub fn parse() {}"),
        ]
        .into_iter()
        .map(|(module, text)| (source(module), text.to_owned()))
        .collect();

        let got = door_claims_in("use json::parse for source", &files)
            .unwrap_or_else(|reason| panic!("the root alias must resolve to the door: {reason}"));
        assert_eq!(
            got,
            (
                Vec::new(),
                vec![(source("l0_base/json"), "parse".to_owned())]
            )
        );
    }
}
