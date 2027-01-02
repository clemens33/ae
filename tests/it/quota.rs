//! Quota command surface over a hermetic vendor-cache rig.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build and inspect real directories; the boundary is about what product code may reach"
)]

use std::path::PathBuf;

const NOW: i64 = 1_788_858_600; // 2026-09-08T09:10:00Z
const FIRST_ID: &str = "01a08046-1974-7352-ade3-81a786200795";
const SECOND_ID: &str = "01a08046-2000-7abc-8abc-aaaaaaaaaaaa";
const THIRD_ID: &str = "01a08046-2100-7abc-8abc-bbbbbbbbbbbb";
const FOURTH_ID: &str = "01a08046-2200-7abc-8abc-cccccccccccc";

/// Locate a complete column name in the ASCII quota header.
pub(super) fn column_offset(header: &str, name: &str) -> usize {
    format!(" {header} ")
        .find(&format!(" {name} "))
        .unwrap_or_else(|| panic!("no {name} column: {header}"))
}

fn rig(tag: &str) -> PathBuf {
    let root = super::cli::OwnedScratch::root("quota", tag).keep();
    std::fs::create_dir_all(root.join(".codex/sessions/2026/09/08"))
        .expect("quota rig directories");
    std::fs::create_dir_all(root.join("sessions/session")).expect("session directory");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "claude = claude\n",
            "work = claude config_home=$HOME/.claude-work\n",
            "codex = codex\n",
            "[profiles]\n",
            "fablex = claude --model fable\n",
            "fable5 = claude --model fable\n",
            "opusx = claude --model opus\n",
            "workx = work --model fable\n",
            "astrax = codex --model astra\n",
            "solx = codex --model sol\n",
            "grok46 = grok --model grok-4.6\n",
            "opencode = opencode\n",
            "gemini = gemini\n",
        ),
    )
    .expect("config");
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nmode=local\norigin={}\nwork_dir={}\nseat.main=lead\nprofile.main=astrax\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\nseat.worker.0=reviewer\nprofile.worker.0=solx\nharness_session.worker.0={SECOND_ID}\nagent_bin.worker.0=codex\n",
            root.display(),
            root.display(),
        ),
    )
    .expect("meta");
    std::fs::write(
        root.join(".claude.json"),
        include_bytes!("../fixtures/quota/claude-cache.json"),
    )
    .expect("Claude cache");
    std::fs::create_dir_all(root.join(".claude-work")).expect("custom Claude home");
    let custom_cache =
        String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
            .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(
        root.join(".claude-work/.claude.json"),
        custom_cache.as_bytes(),
    )
    .expect("custom Claude cache");
    for id in [FIRST_ID, SECOND_ID] {
        std::fs::write(
            root.join(format!(
                ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
            )),
            include_bytes!("../fixtures/quota/codex-rollout.jsonl"),
        )
        .expect("Codex rollout");
    }
    root
}

/// `ae::quota::run` in this process would start the real agy on the caller's account.
#[test]
fn the_shared_rig_names_no_agy_command() {
    let root = rig("no-agy");
    let config = std::fs::read_to_string(root.join("config")).expect("rig config");
    assert!(!config.split_whitespace().any(|word| word == "agy"));
    let _ = std::fs::remove_dir_all(root);
}

fn run_quota(root: &std::path::Path) -> String {
    run_quota_with_home(root, Some(root))
}

fn run_quota_with_home(root: &std::path::Path, home: Option<&std::path::Path>) -> String {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = ae::quota::run(
        &ae::quota::Inputs {
            home,
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        &mut stdout,
        &mut stderr,
    )
    .expect("quota runs");
    assert_eq!(code, 0);
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    String::from_utf8(stdout).expect("UTF-8 table")
}

fn add_codex_session(root: &std::path::Path, name: &str, id: &str, rollout: &[u8]) {
    let session = root.join("sessions").join(name);
    std::fs::create_dir_all(&session).expect("session directory");
    std::fs::write(
        session.join("meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=astrax\nharness_session.main={id}\nagent_bin.main=codex\n"
        ),
    )
    .expect("session meta");
    let day = root.join(".codex/sessions/2026/09/08");
    std::fs::write(
        day.join(format!("rollout-2026-09-08T09-00-00-{id}.jsonl")),
        rollout,
    )
    .expect("Codex rollout");
}

#[test]
fn ae_quota_renders_fixture_caches_missing_scopes_and_unsupported_clients() {
    let root = rig("golden");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = ae::quota::run(
        &ae::quota::Inputs {
            home: Some(&root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        &mut stdout,
        &mut stderr,
    )
    .expect("quota runs");
    assert_eq!(code, 0);
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    assert_eq!(
        String::from_utf8(stdout).expect("UTF-8 table"),
        include_str!("../fixtures/quota/expected.stdout")
    );
    let rendered = include_str!("../fixtures/quota/expected.stdout");
    assert!(rendered.lines().all(|line| line.chars().count() <= 200));
    assert_eq!(rendered.matches("unidentified").count(), 1);
    let _ = std::fs::remove_dir_all(root);
}

fn run_quota_json(root: &std::path::Path, now: i64) -> String {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = ae::quota::run_as(
        &ae::quota::Inputs {
            home: Some(root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now,
        },
        ae::quota::Format::Json,
        &mut stdout,
        &mut stderr,
    )
    .expect("quota runs");
    assert_eq!(code, 0);
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    String::from_utf8(stdout).expect("UTF-8 document")
}

fn items(value: Option<&ae::json::Value>) -> &[ae::json::Value] {
    match value {
        Some(ae::json::Value::Arr(items)) => items,
        other => panic!("expected an array, got {other:?}"),
    }
}

const RESET_TOMORROW: &str = "2026-09-09T10:10+01:00";
const RESET_NEXT_DAY: &str = "2026-09-10T09:10+00:00";

fn declared_reset_json(declaration: &str, now: i64) -> ae::json::Value {
    let root = rig("json-reset-expiry");
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\ncx = codex manual_resets={declaration}\n[profiles]\nastrax = cx --model astra\nsolx = cx --model sol\n"
        ),
    )
    .expect("declared config");
    let text = run_quota_json(&root, now);
    let _ = std::fs::remove_dir_all(root);
    ae::json::parse(&text).expect("quota JSON")
}

fn declared_resets(document: &ae::json::Value) -> &ae::json::Value {
    items(document.get("scopes"))[0]
        .get("manual_resets")
        .expect("scope states its manual reset declaration")
}

#[test]
fn ae_quota_json_states_the_declared_reset_count() {
    let document = declared_reset_json(&format!("{RESET_TOMORROW},{RESET_NEXT_DAY}"), NOW);
    assert_eq!(
        declared_resets(&document).get("count"),
        Some(&ae::json::Value::Num(2))
    );
    let scopes = items(document.get("scopes"));
    assert_eq!(scopes.len(), 2, "two rollout groups for one account");
    assert_eq!(scopes[1].get("manual_resets"), Some(&ae::json::Value::Null));
}

#[test]
fn ae_quota_json_states_the_next_reset_expiry_at_its_utc_instant() {
    let document = declared_reset_json(&format!("{RESET_NEXT_DAY},{RESET_TOMORROW}"), NOW);
    let next = declared_resets(&document)
        .get("next_expiry")
        .expect("next expiry");
    assert_eq!(
        next.get("expires_at"),
        Some(&ae::json::Value::Num(1_788_945_000))
    );
}

#[test]
fn ae_quota_json_states_the_seconds_until_the_next_reset_expiry() {
    let document = declared_reset_json(&format!("{RESET_TOMORROW},{RESET_NEXT_DAY}"), NOW + 1);
    let next = declared_resets(&document)
        .get("next_expiry")
        .expect("next expiry");
    assert_eq!(
        next.get("remaining_secs"),
        Some(&ae::json::Value::Num(86_399))
    );
}

#[test]
fn ae_quota_json_lists_all_unexpired_reset_expiries_including_duplicates() {
    let declaration = format!("{RESET_NEXT_DAY},{RESET_TOMORROW},{RESET_TOMORROW}");
    let document = declared_reset_json(&declaration, NOW);
    assert_eq!(
        items(declared_resets(&document).get("expiry_times")),
        [1_788_945_000, 1_788_945_000, 1_789_031_400].map(ae::json::Value::Num)
    );
}

#[test]
fn ae_quota_json_states_each_due_reset_advisory_with_its_scope_and_expiry() {
    let document = declared_reset_json(RESET_TOMORROW, NOW);
    let advisories = items(document.get("reset_expiry_advisories"));
    assert_eq!(advisories.len(), 1, "one advisory for both rollouts");
    assert_eq!(advisories[0].get_str("scope"), Some("codex · cx"));
    assert_eq!(
        advisories[0].get("expires_at"),
        Some(&ae::json::Value::Num(1_788_945_000))
    );

    // The fixture's weekly reset is 2026-09-15T10:00:00Z, before this expiry.
    let document = declared_reset_json("2026-09-16T09:10+00:00", NOW);
    assert!(items(document.get("reset_expiry_advisories")).is_empty());
}

#[test]
fn ae_quota_json_states_an_undated_reset_count_with_no_expiry() {
    let document = declared_reset_json("4", NOW);
    let expected = ae::json::parse(r#"{"count":4,"next_expiry":null,"expiry_times":[]}"#)
        .expect("expected JSON");
    assert_eq!(declared_resets(&document), &expected);
    assert!(items(document.get("reset_expiry_advisories")).is_empty());
}

#[test]
fn ae_quota_json_drops_a_dated_reset_at_its_exact_expiry() {
    let declaration = format!("{RESET_TOMORROW},{RESET_NEXT_DAY}");
    for (now, expected) in [
        (
            1_788_944_999,
            r#"{"count":2,"next_expiry":{"expires_at":1788945000,"remaining_secs":1},"expiry_times":[1788945000,1789031400]}"#,
        ),
        (
            1_788_945_000,
            r#"{"count":1,"next_expiry":{"expires_at":1789031400,"remaining_secs":86400},"expiry_times":[1789031400]}"#,
        ),
        (
            1_789_031_400,
            r#"{"count":0,"next_expiry":null,"expiry_times":[]}"#,
        ),
    ] {
        let document = declared_reset_json(&declaration, now);
        let expected = ae::json::parse(expected).expect("expected JSON");
        assert_eq!(declared_resets(&document), &expected, "at {now}");
    }
}

/// The fixture's known numbers, authored by hand in `expected.json`: the two Codex rollouts, the
/// default and the custom Claude home, and the three clients with no local quota source.
#[test]
fn ae_quota_json_states_every_table_row_as_data() {
    let root = rig("json-golden");
    let text = run_quota_json(&root, NOW);
    assert!(
        text.ends_with("}\n") && text.matches('\n').count() == 1,
        "one document on one line: {text}"
    );
    let got = ae::json::parse(&text).expect("the document parses");
    let want = ae::json::parse(include_str!("../fixtures/quota/expected.json"))
        .expect("the expected document parses");
    for key in ["version", "now", "notes"] {
        assert_eq!(got.get(key), want.get(key), "{key}");
    }
    let (got_scopes, want_scopes) = (items(got.get("scopes")), items(want.get("scopes")));
    assert_eq!(got_scopes.len(), want_scopes.len(), "{text}");
    for (index, (got, want)) in got_scopes.iter().zip(want_scopes).enumerate() {
        for key in [
            "profiles",
            "scope",
            "tool",
            "plan",
            "rollout_owner",
            "credits",
            "summary",
        ] {
            assert_eq!(got.get(key), want.get(key), "scope {index} {key}");
        }
        let (got, want) = (items(got.get("windows")), items(want.get("windows")));
        assert_eq!(got.len(), want.len(), "scope {index} windows");
        for (row, (got, want)) in got.iter().zip(want).enumerate() {
            assert_eq!(got, want, "scope {index} window {row}");
        }
    }
    assert_eq!(got, want, "no key beyond the expected document");
    // The table is the default and does not move: the flag changes the print, not the read.
    let mut table = Vec::new();
    let code = ae::quota::run_as(
        &ae::quota::Inputs {
            home: Some(&root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        ae::quota::Format::Table,
        &mut table,
        &mut Vec::new(),
    )
    .expect("quota runs");
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(table).expect("UTF-8 table"),
        include_str!("../fixtures/quota/expected.stdout")
    );
    let _ = std::fs::remove_dir_all(root);
}

/// The fixture's account reports `claude_max` / `default_claude_max_20x` and fetched its profile at
/// 1788855960 (44 minutes before `NOW`, the table's `reported 44m ago`): the default Claude home's
/// scope states that as a name and a moment under `plan`, keeps `scope` the plain name the plan-less
/// table draws, and the custom home, which reports none, stays `null`.
#[test]
fn ae_quota_json_states_a_reported_plan_as_a_name_and_a_moment() {
    let root = rig("json-plan");
    std::fs::write(
        root.join(".claude.json"),
        include_bytes!("../fixtures/quota/claude-plan.json"),
    )
    .expect("plan cache");
    let text = run_quota_json(&root, NOW);
    let _ = std::fs::remove_dir_all(&root);

    let got = ae::json::parse(&text).expect("the document parses");
    let scopes = items(got.get("scopes"));
    let want = ae::json::parse(r#"{"label":"claude max 20x","reported_at":1788855960}"#)
        .expect("the expected plan parses");
    let plan = |index: usize| scopes[index].get("plan");
    assert_eq!(plan(2), Some(&want), "{text}");
    assert_eq!(
        scopes[2].get("scope"),
        Some(&ae::json::Value::Str("claude · ~/.claude".to_owned())),
        "the plan is beside the scope name, never in it: {text}"
    );
    for index in [0, 1, 3, 4, 5, 6] {
        assert_eq!(
            plan(index),
            Some(&ae::json::Value::Null),
            "scope {index}: {text}"
        );
    }
}

#[test]
fn ae_quota_json_states_declared_resets_credits_and_a_spend_cap() {
    let root = rig("json-declared");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "codex = codex manual_resets=1\n",
            "[profiles]\n",
            "astrax = codex --model astra\n",
        ),
    )
    .expect("declared config");
    let plant = |root: &std::path::Path, account: &str| {
        let fixture =
            String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
                .replace("\"used_percent\":7.0", "\"used_percent\":95.0")
                .replace(
                    "\"plan_type\":\"pro\"",
                    &format!("\"plan_type\":\"pro\",{account}"),
                );
        for id in [FIRST_ID, SECOND_ID] {
            std::fs::write(
                root.join(format!(
                    ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
                )),
                &fixture,
            )
            .expect("planted rollout");
        }
    };
    let first_scope = |text: &str| {
        let doc = ae::json::parse(text).expect("the document parses");
        items(doc.get("scopes"))[0].clone()
    };
    plant(
        &root,
        "\"credits\":{\"has_credits\":true,\"unlimited\":false,\"balance\":\"12.50\"},\"spend_control_reached\":false",
    );
    let scope = first_scope(&run_quota_json(&root, NOW));
    // A fresh balance outranks the declared reset: the window runs on credits,
    // so no threshold binds it, and the balance reads normalized, never rounded.
    assert_eq!(
        scope.get("credits"),
        ae::json::parse(r#"{"state":"available","balance":12.5}"#)
            .ok()
            .as_ref()
    );
    let window = &items(scope.get("windows"))[0];
    assert_eq!(window.get("used_percent"), Some(&ae::json::Value::Num(95)));
    assert_eq!(
        window.get("effective_percent"),
        ae::json::parse("0").ok().as_ref()
    );
    assert_eq!(window.get_str("derivation"), Some("credits"));
    let _ = std::fs::remove_dir_all(&root);

    let capped = rig("json-capped");
    std::fs::write(
        capped.join("config"),
        concat!(
            "[clients]\n",
            "codex = codex manual_resets=4\n",
            "[profiles]\n",
            "astrax = codex --model astra\n",
        ),
    )
    .expect("capped config");
    plant(
        &capped,
        "\"credits\":{\"has_credits\":false,\"unlimited\":false,\"balance\":\"0\"},\"spend_control_reached\":true",
    );
    let scope = first_scope(&run_quota_json(&capped, NOW));
    assert_eq!(
        scope.get("credits"),
        ae::json::parse(r#"{"state":"spend-cap","balance":null}"#)
            .ok()
            .as_ref()
    );
    let window = &items(scope.get("windows"))[0];
    assert_eq!(window.get("used_percent"), Some(&ae::json::Value::Num(95)));
    assert_eq!(
        window.get("effective_percent"),
        Some(&ae::json::Value::Num(100))
    );
    assert_eq!(window.get_str("derivation"), Some("spend-cap"));
    let _ = std::fs::remove_dir_all(&capped);
}

#[test]
fn public_quota_takes_json_once_and_refuses_everything_else_with_exit_two() {
    let root = rig("json-public");
    let run = |args: &[&str]| {
        crate::cli::ae()
            .env("HOME", &root)
            .env("AE_HOME", &root)
            .env("CONFIG_FILE", root.join("config"))
            .current_dir(&root)
            .args(args)
            .output()
            .expect("quota command")
    };
    let ok = run(&["quota", "--json"]);
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
    assert!(
        ok.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let text = String::from_utf8(ok.stdout).expect("UTF-8 document");
    assert_eq!(text.matches('\n').count(), 1, "{text}");
    let doc = ae::json::parse(&text).expect("the document parses");
    assert_eq!(doc.get("version"), Some(&ae::json::Value::Num(1)));
    assert!(!items(doc.get("scopes")).is_empty(), "{text}");
    for (args, word) in [
        (&["quota", "--json", "--json"][..], "--json"),
        (&["quota", "--bogus"][..], "--bogus"),
        (&["quota", "extra"][..], "extra"),
        (&["quota", "--json", "extra"][..], "extra"),
    ] {
        let refused = run(args);
        assert_eq!(refused.status.code(), Some(2), "{args:?}");
        assert!(refused.stdout.is_empty(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&refused.stderr),
            format!("ae quota: unknown argument: {word}\n"),
            "{args:?}"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Regression pin: a planted 5 h rollout, read end to end through `ae quota`.
#[test]
fn a_planted_five_hour_rollout_shows_its_pace_once_per_identical_reading() {
    let root = rig("pace");
    let record = |time: &str, used: u32| {
        format!(
            "{{\"timestamp\":\"2026-09-08T{time}Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":{{\"limit_id\":\"codex\",\"plan_type\":\"pro\",\"primary\":{{\"used_percent\":{used}.0,\"window_minutes\":300,\"resets_at\":1788861600}},\"secondary\":null}}}}}}\n"
        )
    };
    let rollout: String = [
        ("08:10:00", 10),
        ("08:25:00", 13),
        ("08:40:00", 16),
        ("08:55:00", 19),
        ("09:05:00", 21),
        // Out of order: a newer, higher reading sits BEFORE the file-last one, which the
        // table shows; the pace endpoint must stay the displayed reading.
        ("09:06:00", 40),
        ("09:05:00", 21),
    ]
    .iter()
    .map(|(time, used)| record(time, *used))
    .collect();
    for id in [FIRST_ID, SECOND_ID] {
        std::fs::write(
            root.join(format!(
                ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
            )),
            &rollout,
        )
        .expect("planted rollout");
    }
    let text = run_quota(&root);
    assert_eq!(
        text.matches("12.0%/h ~6h35m").count(),
        1,
        "11 pp over 55 min; two identical rollouts draw ONE cell: {text}"
    );
    assert!(
        !text.contains('!'),
        "6.5 h to empty, 55 min to the reset: {text}"
    );
    assert!(
        text.lines().all(|line| line.chars().count() <= 200),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn declared_manual_resets_and_reported_credits_drive_the_effective_columns() {
    let root = rig("declared-headroom");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "codex = codex manual_resets=1\n",
            "[profiles]\n",
            "astrax = codex --model astra\n",
        ),
    )
    .expect("declared config");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
        .replace("\"used_percent\":7.0", "\"used_percent\":95.0")
        .replace(
            "\"plan_type\":\"pro\"",
            "\"plan_type\":\"pro\",\"credits\":{\"has_credits\":true,\"unlimited\":false,\"balance\":\"12.50\"},\"spend_control_reached\":false",
        );
    for id in [FIRST_ID, SECOND_ID] {
        std::fs::write(
            root.join(format!(
                ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
            )),
            &fixture,
        )
        .expect("rollout with credits");
    }
    let text = run_quota(&root);
    assert!(
        text.contains("EFFECTIVE  CREDITS"),
        "both derived columns are present: {text}"
    );
    assert!(
        text.contains(" 95%   95% cr     12.5 "),
        "a fresh balance outranks the declared reset and keeps the window shown: {text}"
    );
    assert!(
        text.lines().all(|line| line.chars().count() <= 200),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);

    let capped = rig("spend-capped");
    std::fs::write(
        capped.join("config"),
        concat!(
            "[clients]\n",
            "codex = codex manual_resets=4\n",
            "[profiles]\n",
            "astrax = codex --model astra\n",
        ),
    )
    .expect("capped config");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
        .replace(
            "\"plan_type\":\"pro\"",
            "\"plan_type\":\"pro\",\"credits\":{\"has_credits\":false,\"unlimited\":false,\"balance\":\"0\"},\"spend_control_reached\":true",
        );
    for id in [FIRST_ID, SECOND_ID] {
        std::fs::write(
            capped.join(format!(
                ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
            )),
            &fixture,
        )
        .expect("spend-capped rollout");
    }
    let text = run_quota(&capped);
    assert!(
        text.contains("100%       spend-cap"),
        "a spend cap outranks four declared resets: {text}"
    );
    let _ = std::fs::remove_dir_all(&capped);
}

#[test]
fn conflicting_declarations_on_one_home_render_the_smallest_count_and_the_conflict() {
    for (first, second) in [
        (
            "a = codex config_home=$HOME/.codex-shared manual_resets=1",
            "b = codex config_home=$HOME/.codex-shared manual_resets=0",
        ),
        (
            "a = codex config_home=$HOME/.codex-shared manual_resets=0",
            "b = codex config_home=$HOME/.codex-shared manual_resets=1",
        ),
    ] {
        let root = rig("declared-conflict");
        let shared = root.join(".codex-shared/sessions/2026/09/08");
        std::fs::create_dir_all(&shared).expect("shared rollout day");
        let fixture =
            String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
                .replace("\"used_percent\":7.0", "\"used_percent\":95.0");
        std::fs::write(
            shared.join(format!("rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl")),
            &fixture,
        )
        .expect("shared rollout");
        std::fs::write(
            root.join("config"),
            format!(
                "[clients]\n{first}\n{second}\n[profiles]\nax = a --model x\nbx = b --model y\n"
            ),
        )
        .expect("conflicting config");
        std::fs::write(
            root.join("sessions/session/meta"),
            format!(
                "schema=2\nseat.main=lead\nprofile.main=ax\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\n"
            ),
        )
        .expect("session meta");
        let text = run_quota(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            text.contains(" 95%   95%"),
            "the pessimistic count decides what ae judges: {text}"
        );
        assert!(
            !text.contains("47.5%"),
            "an explicit zero is never overruled: {text}"
        );
        assert_eq!(
            text.matches("manual_resets declared as 0 and 1 for one scope; using 0")
                .count(),
            1,
            "the conflict is visible exactly once: {text}"
        );
    }
}

#[test]
fn a_proven_spend_cap_survives_a_sibling_field_that_asserts_nothing() {
    let record = |timestamp: &str, tail: &str| {
        format!(
            r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{{"used_percent":95.0,"window_minutes":10080,"resets_at":1789445400}},"secondary":null{tail}}}}}}}
"#
        )
    };
    let capped = record(
        "2026-09-08T09:00:00Z",
        r#","credits":{"has_credits":false,"unlimited":false,"balance":"0"},"spend_control_reached":true"#,
    );
    for (label, later) in [
        (
            "a null spend field",
            r#","credits":{"has_credits":true,"unlimited":false,"balance":"5.00"},"spend_control_reached":null"#,
        ),
        (
            "a malformed spend field",
            r#","credits":{"has_credits":true,"unlimited":false,"balance":"5.00"},"spend_control_reached":"yes""#,
        ),
        ("a bucketless unlimited claim", ""),
    ] {
        let root = rig("cap-survives");
        let rollout = if label == "a bucketless unlimited claim" {
            capped.clone()
                + r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"credits":{"has_credits":true,"unlimited":true,"balance":"0"}}}}"#
                + "\n"
        } else {
            capped.clone() + &record("2026-09-08T09:05:00Z", later)
        };
        std::fs::write(
            root.join("config"),
            "[clients]\ncodex = codex manual_resets=1\n[profiles]\nastrax = codex --model astra\n",
        )
        .expect("config");
        std::fs::write(
            root.join(format!(
                ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl"
            )),
            &rollout,
        )
        .expect("rollout");
        let text = run_quota(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            text.contains(" 100%       spend-cap"),
            "{label} asserts nothing, so the rendered cap must stand: {text}"
        );
        assert!(
            !text.contains("47.5%") && !text.contains(" 0%"),
            "{label} must not buy the scope any headroom: {text}"
        );
    }
}

#[test]
fn an_unusable_declared_reset_count_is_ignored_with_one_visible_note() {
    let root = rig("declared-note");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "codex = codex manual_resets=nine\n",
            "[profiles]\n",
            "astrax = codex --model astra\n",
            "solx = codex --model sol\n",
        ),
    )
    .expect("bad declaration config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("manual_resets=nine ignored").count(),
        1,
        "one note for the scope, not one per rollout: {text}"
    );
    assert!(
        text.contains("not a whole count 0-9") && text.contains(" 7%    -"),
        "the rows stay readable and nothing is derived: {text}"
    );
}

#[test]
fn absent_and_unexpected_sources_are_unknown_and_read_error() {
    let root = rig("source-errors");
    std::fs::remove_file(root.join(".claude.json")).expect("remove planted cache");
    std::fs::create_dir(root.join(".claude.json")).expect("unexpected directory source");
    std::fs::remove_file(root.join(".claude-work/.claude.json")).expect("remove custom cache");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = ae::quota::run(
        &ae::quota::Inputs {
            home: Some(&root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        &mut stdout,
        &mut stderr,
    )
    .expect("quota runs");
    assert_eq!(code, 0);
    let text = String::from_utf8(stdout).expect("UTF-8 table");
    assert!(
        text.contains("claude · ~/.claude") && text.contains("read-error"),
        "{text}"
    );
    assert!(
        text.contains("claude · work") && text.contains("unknown"),
        "{text}"
    );
    assert!(stderr.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn client_labels_sharing_one_home_merge_into_one_scope() {
    let root = rig("shared-client-home");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "work = claude config_home=$HOME/.claude-work\n",
            "work-alt = claude config_home=$HOME/.claude-work\n",
            "[profiles]\n",
            "workx = work\n",
            "work-altx = work-alt\n",
        ),
    )
    .expect("profile config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("workx work-altx")
            && text.contains("claude · work, work-alt")
            && text.contains("77%"),
        "{text}"
    );
    assert_eq!(text.matches("claude · work, work-alt").count(), 1, "{text}");
}

#[test]
fn profile_home_assignment_selects_claude_cache_from_effective_home() {
    let root = rig("effective-home");
    let alternate = root.join("alternate");
    std::fs::create_dir_all(&alternate).expect("alternate home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(alternate.join(".claude.json"), cache.as_bytes())
        .expect("alternate default cache");
    std::fs::write(
        root.join("config"),
        format!("[profiles]\nmoved = HOME={} claude\n", alternate.display()),
    )
    .expect("profile config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("moved")
            && text.contains("claude · ~/alternate/.claude")
            && text.contains("77%"),
        "{text}"
    );
    assert!(!text.contains("66%"), "{text}");
}

#[cfg(unix)]
#[test]
fn symlinked_client_home_and_its_target_are_one_scope() {
    use std::os::unix::fs::symlink;

    let root = rig("symlink-client-home");
    let link = root.join(".claude-work");
    let target = root.join("claude-target");
    std::fs::remove_dir_all(&link).expect("remove planted client home");
    std::fs::create_dir_all(&target).expect("target client home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(target.join(".claude.json"), cache.as_bytes()).expect("target cache");
    symlink(&target, &link).expect("client-home symlink");
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\nwork = claude config_home=$HOME/.claude-work\nwork-target = claude config_home={}\n[profiles]\nworkx = work\nwork-targetx = work-target\n",
            target.display()
        ),
    )
    .expect("profile config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("workx work-targetx")
            && text.contains("claude · work, work-target")
            && text.contains("77%"),
        "{text}"
    );
    assert_eq!(
        text.matches("claude · work, work-target").count(),
        1,
        "{text}"
    );
}

#[test]
fn client_resolution_error_is_unknown_without_hiding_other_scopes() {
    let root = rig("client-resolution-error");
    let good = root.join("good-claude");
    std::fs::create_dir_all(&good).expect("good client home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(good.join(".claude.json"), cache.as_bytes()).expect("good cache");
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\nbad = claude config_home=$HOME/.claude-bad\n[profiles]\nbadx = bad\ngoodx = CLAUDE_CONFIG_DIR={} claude\n",
            good.display()
        ),
    )
    .expect("profile config");
    let text = run_quota_with_home(&root, None);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("badx")
            && text.contains("claude · bad")
            && text.contains("unknown")
            && text.contains("HOME")
            && text.contains("unavailable"),
        "{text}"
    );
    assert!(text.contains("goodx") && text.contains("77%"), "{text}");
}

/// The account decision `ae quota` exists to inform is made BEFORE a seat is
/// launched, so a declared client with no profile must be readable now.
#[test]
fn a_client_no_profile_names_is_a_scope_of_its_own() {
    let root = rig("client-without-profile");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "work = claude config_home=$HOME/.claude-work manual_resets=1\n",
            "[profiles]\n",
            "fablex = claude --model fable\n",
        ),
    )
    .expect("client-only config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("claude · work") && text.contains("77%"),
        "the unnamed client is read: {text}"
    );
    assert!(
        text.contains("fablex") && text.contains("66%"),
        "the profile scope is untouched: {text}"
    );
    assert!(
        text.contains("38.5% x1"),
        "its declared reset reaches the one EFFECTIVE derivation: {text}"
    );
    let row = text
        .lines()
        .find(|line| line.contains("claude · work"))
        .expect("the client row");
    assert!(
        row.starts_with("- "),
        "an account with no profile spells its PROFILES cell the table's own absent way: {row:?}"
    );
}

/// One account, one scope. A client one or more profiles ALREADY name must
/// not come back a second time through the client pass.
#[test]
fn a_client_a_profile_already_names_is_not_counted_twice() {
    let root = rig("client-already-named");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "work = claude config_home=$HOME/.claude-work manual_resets=1\n",
            "[profiles]\n",
            "workx = work --model fable\n",
        ),
    )
    .expect("named client config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · work").count(),
        1,
        "exactly one scope per account: {text}"
    );
    assert_eq!(
        text.matches("38.5% x1").count(),
        1,
        "the declaration is applied once, not twice: {text}"
    );
    assert!(
        !text.contains("\n- "),
        "a named client never also renders as a profileless row: {text}"
    );
}

/// The new rows go through the SAME reconciliation the shipped invariant
/// names: two labels on one config home are one account, smallest count wins.
#[test]
fn a_client_only_declaration_is_reconciled_not_applied_beside_the_others() {
    let root = rig("client-only-reconciled");
    let shared = root.join(".codex-shared/sessions/2026/09/08");
    std::fs::create_dir_all(&shared).expect("shared rollout day");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
        .replace("\"used_percent\":7.0", "\"used_percent\":95.0");
    std::fs::write(
        shared.join(format!("rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl")),
        &fixture,
    )
    .expect("shared rollout");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "named = codex config_home=$HOME/.codex-shared manual_resets=1\n",
            "lonely = codex config_home=$HOME/.codex-shared manual_resets=0\n",
            "[profiles]\n",
            "ax = named --model x\n",
        ),
    )
    .expect("reconciled config");
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=ax\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\n"
        ),
    )
    .expect("session meta");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains(" 95%   95%") && !text.contains("47.5%"),
        "a client-only explicit zero still overrules the named label's one: {text}"
    );
    assert_eq!(
        text.matches("manual_resets declared as 0 and 1 for one scope; using 0")
            .count(),
        1,
        "the disagreement is said out loud exactly once: {text}"
    );
    assert_eq!(
        text.matches("codex · named, lonely").count(),
        1,
        "both labels name one account: {text}"
    );
}

/// A declared account that will not resolve is reported, never dropped, and
/// its refusal names the section the operator must edit.
#[test]
fn a_client_only_row_that_cannot_resolve_is_unknown_and_names_its_own_section() {
    let root = rig("client-only-unresolved");
    let good = root.join("good-claude");
    std::fs::create_dir_all(&good).expect("good client home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(good.join(".claude.json"), cache.as_bytes()).expect("good cache");
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\nlonely = claude config_home=$HOME/.claude-lonely\n[profiles]\ngoodx = CLAUDE_CONFIG_DIR={} claude\n",
            good.display()
        ),
    )
    .expect("unresolvable client config");
    let text = run_quota_with_home(&root, None);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("claude · lonely") && text.contains("unknown"),
        "the unresolvable account is still reported: {text}"
    );
    // The status cell wraps, so the refusal is asserted by its parts.
    assert!(
        text.contains("[clients] lonely:") && text.contains("HOME unavailable"),
        "the refusal points at the row the operator wrote: {text}"
    );
    assert!(
        !text.contains("[profiles] lonely"),
        "no profile is invented to blame: {text}"
    );
    assert!(text.contains("goodx") && text.contains("77%"), "{text}");
}

/// C1 — BOTH passes refuse for the same label. Two refusals are two facts and
/// the operator needs both. They are NOT shown as one account: nothing proved
/// these two scopes are the same one, and collapsing them would assert what we
/// cannot observe. What must not happen is the declaration being counted on
/// each row, which is why it is counted at the declaration instead.
#[test]
fn two_refusals_for_one_label_stay_two_rows_and_the_declaration_is_counted_once() {
    let root = rig("both-passes-refuse");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "cc = claude config_home=$HOME/x manual_resets=1\n",
            "[profiles]\n",
            "p = cc\n",
        ),
    )
    .expect("refusing config");
    // `home: None` makes the `$HOME`-rooted client path unresolvable in BOTH
    // passes, each refusing in its own words.
    let text = run_quota_with_home(&root, None);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · cc").count(),
        2,
        "an unproven sameness is rendered as what it is — two rows: {text}"
    );
    // The status cell wraps, so each refusal is asserted by its parts.
    assert!(
        text.contains("[profiles] p via") && text.contains("client 'cc': HOME"),
        "the profile refusal is stated: {text}"
    );
    // "[profiles] p via client 'cc': ..." never contains this fragment, so it
    // is the client refusal and only the client refusal.
    assert!(
        text.contains("[clients] cc: HOME"),
        "the client refusal is not lost: {text}"
    );
    // Neither scope proved a source, so the row that OWNS the declaration
    // proved nothing either: the count is spent nowhere and says so.
    assert_eq!(
        text.matches("no scope claims the count").count(),
        1,
        "an unattributable declaration grants headroom to nobody: {text}"
    );
    assert_eq!(
        text.matches(" x1").count(),
        0,
        "and no row derives EFFECTIVE from it: {text}"
    );
}

/// C2 — the PROFILE refuses (a pane variable it cannot expand) while the bare
/// client resolves. Still two rows: a refusal proves nothing about identity,
/// and `HOME=/other cc --model $MODEL` shows why assuming otherwise is wrong.
/// The declaration lands on the row that PROVED a source, because a row that
/// resolved nothing has no `EFFECTIVE` to spend it on.
#[test]
fn an_unexpandable_profile_is_its_own_row_and_the_proven_scope_takes_the_count() {
    let root = rig("profile-unknown-client-known");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "cc = claude config_home=$HOME/.claude-work manual_resets=1\n",
            "[profiles]\n",
            "p = cc --model $MODEL\n",
        ),
    )
    .expect("pane-variable config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · cc").count(),
        2,
        "the refusal is not folded into the account that did resolve: {text}"
    );
    // The status cell wraps between "depends on" and the variable it names.
    assert!(
        text.contains("pane variable MODEL"),
        "the profile states why it is unknown: {text}"
    );
    assert_eq!(
        text.matches("38.5% x1").count(),
        1,
        "the declaration is counted once, on the row that proved a source: {text}"
    );
    let proven = text
        .lines()
        .find(|line| line.contains("claude · cc") && line.contains("77%"))
        .expect("the resolved row");
    assert!(
        proven.starts_with("- "),
        "the resolved row is the bare client row: {proven:?}"
    );
}

/// Colead case A — a profile that pins its own HOME and separately depends on
/// an UNRELATED pane variable. The variable short-circuits before the config
/// home is resolved, so the row carries no source. Correlating it with the
/// bare client by label would adopt the operator-HOME source and misattribute
/// a profile that actually runs under `HOME=/other`: absence of a source is
/// not proof of sameness, in either direction.
#[test]
fn a_fixed_home_profile_is_never_correlated_with_the_bare_client_by_label() {
    let root = rig("fixed-home-unrelated-variable");
    let other = root.join("other");
    std::fs::create_dir_all(other.join(".claude-work")).expect("other client home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 11");
    std::fs::write(other.join(".claude-work/.claude.json"), cache.as_bytes()).expect("other cache");
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\ncc = claude config_home=$HOME/.claude-work manual_resets=1\n[profiles]\np = HOME={} cc --model $MODEL\n",
            other.display()
        ),
    )
    .expect("fixed-home config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · cc").count(),
        2,
        "the pinned-HOME profile is not merged into the bare client: {text}"
    );
    let pinned = text
        .lines()
        .find(|line| line.starts_with("p "))
        .expect("the profile row");
    assert!(
        text.contains("pane variable MODEL"),
        "the profile row states what it could not resolve: {pinned:?} / {text}"
    );
    assert!(
        !pinned.contains("77%") && !pinned.contains("11%"),
        "it never adopts a source it did not prove: {pinned:?}"
    );
    assert_eq!(
        text.matches("38.5% x1").count(),
        1,
        "one declaration reaches exactly one scope: {text}"
    );
}

/// Colead case B — the transitive bridge. Two DIFFERENT labels whose profiles
/// refuse in identical words must never end up on one row and then hand each
/// other a correlation neither ever proved, which is how one declaration comes
/// back counted twice by a longer path.
#[test]
fn two_labels_refusing_in_the_same_words_never_bridge_into_one_account() {
    let root = rig("transitive-bridge");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "a = claude config_home=$HOME/.claude-a manual_resets=1\n",
            "b = claude config_home=$HOME/.claude-b manual_resets=1\n",
            "[profiles]\n",
            "pa = a --model $SHARED\n",
            "pb = b --model $SHARED\n",
        ),
    )
    .expect("bridge config");
    for name in [".claude-a", ".claude-b"] {
        std::fs::create_dir_all(root.join(name)).expect("client home");
        let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
            .replace("\"percent\": 66", "\"percent\": 50");
        std::fs::write(root.join(name).join(".claude.json"), cache.as_bytes()).expect("cache");
    }
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · a, b").count(),
        0,
        "two labels refusing alike are never one scope: {text}"
    );
    assert_eq!(
        text.matches("claude · a").count() - text.matches("claude · a, ").count(),
        2,
        "label a keeps its refusing row and its resolved row, and no more: {text}"
    );
    assert_eq!(
        text.matches("25% x1").count(),
        2,
        "each label's own declaration reaches exactly one of its own scopes: {text}"
    );
    assert_eq!(
        text.matches("manual_resets is counted on this scope only")
            .count(),
        2,
        "each label says once that it spans more than one scope: {text}"
    );
}

#[cfg(unix)]
#[test]
fn implicit_claude_profiles_do_not_merge_distinct_sources_after_home_canonicalization() {
    use std::os::unix::fs::symlink;

    let make_root = |tag: &str, profile: &str| {
        let root = rig(tag);
        let shared = root.join("shared-store");
        let a = root.join("a");
        let b = root.join("b");
        std::fs::create_dir_all(shared.join(".claude")).expect("shared Claude store");
        std::fs::create_dir_all(&a).expect("home a");
        std::fs::create_dir_all(&b).expect("home b");
        symlink(shared.join(".claude"), a.join(".claude")).expect("a store symlink");
        symlink(shared.join(".claude"), b.join(".claude")).expect("b store symlink");
        let fixture =
            String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"));
        std::fs::write(
            a.join(".claude.json"),
            fixture.replace("\"percent\": 66", "\"percent\": 11"),
        )
        .expect("a cache");
        std::fs::write(
            b.join(".claude.json"),
            fixture.replace("\"percent\": 66", "\"percent\": 77"),
        )
        .expect("b cache");
        let home = if profile == "a" { &a } else { &b };
        std::fs::write(
            root.join("config"),
            format!("[profiles]\n{profile} = HOME={} claude\n", home.display()),
        )
        .expect("profile config");
        root
    };
    let a_root = make_root("implicit-claude-a", "a");
    let a_text = run_quota(&a_root);
    let _ = std::fs::remove_dir_all(&a_root);
    let b_root = make_root("implicit-claude-b", "b");
    let b_text = run_quota(&b_root);
    let _ = std::fs::remove_dir_all(&b_root);

    // Rebuild with scratch-root HOME assignments so canonicalized stores collide.
    let both_root = rig("implicit-claude-both");
    let shared = both_root.join("shared-store");
    let a = both_root.join("a");
    let b = both_root.join("b");
    std::fs::create_dir_all(shared.join(".claude")).expect("shared Claude store");
    std::fs::create_dir_all(&a).expect("home a");
    std::fs::create_dir_all(&b).expect("home b");
    symlink(shared.join(".claude"), a.join(".claude")).expect("a store symlink");
    symlink(shared.join(".claude"), b.join(".claude")).expect("b store symlink");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"));
    std::fs::write(
        a.join(".claude.json"),
        fixture.replace("\"percent\": 66", "\"percent\": 11"),
    )
    .expect("a cache");
    std::fs::write(
        b.join(".claude.json"),
        fixture.replace("\"percent\": 66", "\"percent\": 77"),
    )
    .expect("b cache");
    std::fs::write(
        both_root.join("config"),
        format!(
            "[profiles]\na = HOME={} claude\nb = HOME={} claude\n",
            a.display(),
            b.display()
        ),
    )
    .expect("profile config");
    let both_text = run_quota(&both_root);
    let _ = std::fs::remove_dir_all(&both_root);

    assert!(a_text.contains("11%"), "{a_text}");
    assert!(b_text.contains("77%"), "{b_text}");
    let separate_evidence = both_text.contains("11%") && both_text.contains("77%");
    let explicit_ambiguity =
        both_text.contains("unknown") && !both_text.contains("11%") && !both_text.contains("77%");
    assert!(separate_evidence || explicit_ambiguity, "{both_text}");
}

#[test]
fn retained_codex_rollout_uses_recorded_config_home_after_profile_change() {
    let root = rig("retained-recorded-home");
    let a = root.join("codex-a");
    let b = root.join("codex-b");
    let day_a = a.join("sessions/2026/09/08");
    let day_b = b.join("sessions/2026/09/08");
    std::fs::create_dir_all(&day_a).expect("A rollout dir");
    std::fs::create_dir_all(&day_b).expect("B rollout dir");
    let recorded_a = std::fs::canonicalize(&a).expect("canonical A home");
    let fixture = include_bytes!("../fixtures/quota/codex-rollout.jsonl");
    std::fs::write(
        day_a.join(format!("rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl")),
        fixture,
    )
    .expect("A rollout");
    let changed = String::from_utf8_lossy(fixture).replace("7.0", "91.0");
    std::fs::write(
        day_b.join(format!("rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl")),
        changed,
    )
    .expect("B rollout");
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=p\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            recorded_a.display()
        ),
    )
    .expect("recorded meta");
    let meta_before =
        std::fs::read_to_string(root.join("sessions/session/meta")).expect("read recorded meta");
    let parsed_meta = ae::meta::Meta::parse(&meta_before);
    assert_eq!(
        parsed_meta.roster()[0].config_home,
        ae::meta::RecordedConfigHome::Path(recorded_a.clone())
    );
    std::fs::write(
        root.join("config"),
        format!("[profiles]\np = CODEX_HOME={} codex\n", a.display()),
    )
    .expect("control config");
    let control = run_quota(&root);
    std::fs::write(
        root.join("config"),
        format!("[profiles]\np = CODEX_HOME={} codex\n", b.display()),
    )
    .expect("changed config");
    let changed = run_quota(&root);
    let meta_after =
        std::fs::read_to_string(root.join("sessions/session/meta")).expect("read unchanged meta");
    assert_eq!(meta_after, meta_before);
    let _ = std::fs::remove_dir_all(&root);

    assert!(control.contains("7%"), "{control}");
    assert!(!changed.contains("91%"), "{changed}");
    assert!(
        changed.contains("7%") || changed.contains("unknown"),
        "{changed}"
    );
}

#[test]
fn quota_marks_unobserved_parameter_home_unknown_but_launch_resolves_injected_value() {
    let root = rig("parameter-home");
    std::fs::write(
        root.join("config"),
        "[profiles]\np = CLAUDE_CONFIG_DIR=${AE_QUOTA_HOME:-$HOME/.claude-work} claude\n",
    )
    .expect("profile config");
    let quota_text = run_quota(&root);
    let cfg = ae::config::parse_identity(
        "[profiles]\np = CLAUDE_CONFIG_DIR=${AE_QUOTA_HOME:-$HOME/.claude-work} claude\n",
    )
    .expect("identity config");
    let command = cfg
        .command("p", Some(&root))
        .expect("profile command")
        .expect("profile");
    let other = root.join("other");
    let resolved =
        ae::launch_cmd::config_home(&command, ae::tool::ToolKind::Claude, &|name| match name {
            "HOME" => Some(root.display().to_string()),
            "AE_QUOTA_HOME" => Some(other.display().to_string()),
            _ => None,
        });
    eprintln!(
        "quota output:\n{quota_text}launch resolved home: {}",
        resolved.shown()
    );
    assert_eq!(resolved, ae::launch_cmd::Resolved::Path(other));
    let _ = std::fs::remove_dir_all(&root);

    assert!(!quota_text.contains("77%"), "{quota_text}");
    let normalized = quota_text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains("depends on pane variable AE_QUOTA_HOME"),
        "{quota_text}"
    );
}

#[test]
fn quota_self_referential_claude_config_dir_fallback_is_unknown_before_launch_injection() {
    let root = rig("parameter-home-claude-config-dir");
    let config =
        "[profiles]\np = CLAUDE_CONFIG_DIR=${CLAUDE_CONFIG_DIR:-$HOME/.claude-work} claude\n";
    std::fs::write(root.join("config"), config).expect("profile config");
    let cfg = ae::config::parse_identity(config).expect("identity config");
    let command = cfg
        .command("p", Some(&root))
        .expect("profile command")
        .expect("profile");
    let other = root.join("other");
    let resolved =
        ae::launch_cmd::config_home(&command, ae::tool::ToolKind::Claude, &|name| match name {
            "HOME" => Some(root.display().to_string()),
            "CLAUDE_CONFIG_DIR" => Some(other.display().to_string()),
            _ => None,
        });
    let quota_text = run_quota(&root);
    eprintln!(
        "quota output:\n{quota_text}launch resolved home: {}",
        resolved.shown()
    );
    assert_eq!(resolved, ae::launch_cmd::Resolved::Path(other));
    let _ = std::fs::remove_dir_all(&root);

    assert!(!quota_text.contains("77%"), "{quota_text}");
    let normalized = quota_text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains("depends on pane variable CLAUDE_CONFIG_DIR"),
        "{quota_text}"
    );
}

#[test]
fn quota_nested_home_plus_claude_config_dir_fallback_is_unknown_before_launch_injection() {
    let root = rig("nested-home-plus-claude-config-dir");
    let config = "[profiles]\np = CLAUDE_CONFIG_DIR=${HOME:+${CLAUDE_CONFIG_DIR:-$HOME/.claude-work}} claude\n";
    std::fs::write(root.join("config"), config).expect("profile config");
    let cfg = ae::config::parse_identity(config).expect("identity config");
    let command = cfg
        .command("p", Some(&root))
        .expect("profile command")
        .expect("profile");
    let other = root.join("other");
    let resolved =
        ae::launch_cmd::config_home(&command, ae::tool::ToolKind::Claude, &|name| match name {
            "HOME" => Some(root.display().to_string()),
            "CLAUDE_CONFIG_DIR" => Some(other.display().to_string()),
            _ => None,
        });
    assert_eq!(resolved, ae::launch_cmd::Resolved::Path(other));
    let quota_text = run_quota(&root);
    eprintln!(
        "quota output:\n{quota_text}launch resolved home: {}",
        resolved.shown()
    );
    let _ = std::fs::remove_dir_all(&root);

    assert!(!quota_text.contains("77%"), "{quota_text}");
    assert!(
        quota_text.contains("unknown")
            || quota_text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains("depends on pane variable CLAUDE_CONFIG_DIR"),
        "{quota_text}"
    );
}

#[test]
fn mixed_recorded_and_legacy_codex_same_profile_do_not_cross_attribute_rollouts() {
    let root = rig("mixed-recorded-legacy");
    let a = root.join("codex-a");
    let b = root.join("codex-b");
    let day_a = a.join("sessions/2026/09/08");
    let day_b = b.join("sessions/2026/09/08");
    std::fs::create_dir_all(&day_a).expect("A rollout dir");
    std::fs::create_dir_all(&day_b).expect("B rollout dir");
    let fixture = include_bytes!("../fixtures/quota/codex-rollout.jsonl");
    let a_seven = fixture.to_vec();
    let b_ninety_one = String::from_utf8_lossy(fixture).replace("7.0", "91.0");
    let a_seventy_seven = String::from_utf8_lossy(fixture).replace("7.0", "77.0");
    std::fs::write(
        day_a.join(format!("rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl")),
        a_seven,
    )
    .expect("A/X rollout");
    std::fs::write(
        day_b.join(format!("rollout-2026-09-08T09-00-00-{SECOND_ID}.jsonl")),
        b_ninety_one,
    )
    .expect("B/Y rollout");
    std::fs::write(
        day_a.join(format!("rollout-2026-09-08T09-00-00-{SECOND_ID}.jsonl")),
        a_seventy_seven,
    )
    .expect("A/Y copied rollout");
    std::fs::write(
        root.join("config"),
        format!("[profiles]\np = CODEX_HOME={} codex\n", b.display()),
    )
    .expect("profile config");
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nseat.main=legacy\nprofile.main=p\nharness_session.main={SECOND_ID}\nagent_bin.main=codex\n"
        ),
    )
    .expect("legacy meta");
    let control = run_quota(&root);
    let recorded_a = std::fs::canonicalize(&a).expect("canonical A home");
    std::fs::create_dir_all(root.join("sessions/recorded")).expect("recorded session directory");
    std::fs::write(
        root.join("sessions/recorded/meta"),
        format!(
            "schema=2\nseat.main=recorded\nprofile.main=p\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            recorded_a.display()
        ),
    )
    .expect("recorded meta");
    let meta_before =
        std::fs::read_to_string(root.join("sessions/recorded/meta")).expect("recorded meta before");
    let mixed = run_quota(&root);
    let meta_after =
        std::fs::read_to_string(root.join("sessions/recorded/meta")).expect("recorded meta after");
    assert_eq!(meta_after, meta_before);
    let _ = std::fs::remove_dir_all(&root);

    assert!(control.contains("91%"), "{control}");
    assert!(!control.contains("77%"), "{control}");
    assert!(mixed.contains("7%") && mixed.contains("91%"), "{mixed}");
    assert!(!mixed.contains("77%"), "{mixed}");
}

#[test]
fn changed_config_home_never_relabels_a_retained_rollout() {
    let root = rig("retained-home");
    let changed = root.join(".codex-b/sessions/2026/09/08");
    std::fs::create_dir_all(&changed).expect("changed Codex home");
    let changed_rollout =
        String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
            .replace("7.0", "91.0");
    std::fs::write(
        changed.join(format!("rollout-2026-09-08T09-00-00-{SECOND_ID}.jsonl")),
        changed_rollout,
    )
    .expect("changed-home rollout");
    std::fs::write(
        root.join("config"),
        "[profiles]\nchanged = CODEX_HOME=$HOME/.codex-b codex\n",
    )
    .expect("changed profile");
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=changed\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\n"
        ),
    )
    .expect("changed meta");
    let mut stdout = Vec::new();
    let code = ae::quota::run(
        &ae::quota::Inputs {
            home: Some(&root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        &mut stdout,
        &mut Vec::new(),
    )
    .expect("quota runs");
    let text = String::from_utf8(stdout).expect("UTF-8 table");
    assert_eq!(code, 0);
    assert!(
        text.contains("codex · ~/.codex-b · unidentified") && text.contains("(session:lead)"),
        "{text}"
    );
    assert!(!text.contains("91%") && !text.contains("7%"), "{text}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn quota_helper_is_read_only_and_starts_no_tmux_or_vendor_process() {
    let root = rig("helper-observational");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("sentinel bin");
    let marker = root.join("invoked");
    for name in [
        "tmux", "claude", "codex", "grok", "agy", "opencode", "gemini",
    ] {
        let path = bin.join(name);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf called > '{}'\nexit 99\n",
                marker.display()
            ),
        )
        .expect("sentinel program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("executable sentinel");
        }
    }
    let before = crate::cli::byte_tree(&root);
    let session = root.join("sessions/session");
    let out = crate::cli::ae()
        .env("HOME", &root)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .env("PATH", &bin)
        .current_dir(&root)
        .args(["_quota", session.to_str().expect("session path")])
        .output()
        .expect("quota helper should run");
    assert!(out.status.success(), "{:?}", out.status);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("codex · ~/.codex · unidentified") && stdout.contains("(session:lead)"),
        "{stdout}"
    );
    assert_eq!(
        crate::cli::byte_tree(&root),
        before,
        "quota helper changed scratch HOME bytes"
    );
    assert!(!marker.exists(), "quota helper executed a sentinel program");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn fifo_and_symlink_vendor_sources_are_read_errors_without_being_opened() {
    use std::os::unix::fs::symlink;

    let root = rig("hostile-nodes");
    std::fs::remove_file(root.join(".claude.json")).expect("remove regular Claude cache");
    crate::cli::mkfifo(&root.join(".claude.json"));
    let rollout = root.join(format!(
        ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{FIRST_ID}.jsonl"
    ));
    std::fs::remove_file(&rollout).expect("remove regular Codex rollout");
    symlink(root.join("config"), &rollout).expect("rollout symlink");
    let mut stdout = Vec::new();
    ae::quota::run(
        &ae::quota::Inputs {
            home: Some(&root),
            global: Some(&root.join("config")),
            local: None,
            sessions: Some(&root.join("sessions")),
            now: NOW,
        },
        &mut stdout,
        &mut Vec::new(),
    )
    .expect("quota refuses hostile nodes without blocking");
    let text = String::from_utf8(stdout).expect("UTF-8 table");
    assert!(text.matches("read-error").count() >= 2, "{text}");
    let _ = std::fs::remove_dir_all(root);
}

/// Four seats on one home and one seat on another home of the same client, all with the same
/// percent and reset. The table has one row per home and still counts the rollout past the
/// display cap. `--json` keeps each reading.
///
/// Kills: a row per rollout, one row for two homes, and a fold in what `--json` prints.
#[test]
fn one_codex_home_is_one_row_per_window_and_json_keeps_each_reading() {
    let root = rig("one-row");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"));
    let newest = fixture.replace("09:01:00.000Z", "09:04:00.000Z");
    add_codex_session(&root, "session-2", THIRD_ID, newest.as_bytes());
    let older = fixture.replace("\"used_percent\":7.0", "\"used_percent\":6.0");
    add_codex_session(&root, "session-3", FOURTH_ID, older.as_bytes());
    let text = run_quota(&root);
    let rows: Vec<&str> = (text.lines())
        .filter(|line| line.contains("codex (pro) "))
        .collect();
    assert_eq!(rows.len(), 1, "{text}");
    assert!(
        rows[0].contains(" 7% ") && rows[0].contains(" 6m ago"),
        "{text}"
    );
    assert!(text.contains("(session-2:lead)"), "the newest seat: {text}");
    assert!(
        text.contains("+1 rollout not shown"),
        "the cap stays: {text}"
    );
    let document = ae::json::parse(&run_quota_json(&root, NOW)).expect("quota JSON");
    let single = items(document.get("scopes")).iter().filter(|scope| {
        scope.get_str("tool") == Some("codex") && scope.get_str("rollout_owner").is_some()
    });
    assert_eq!(single.count(), 3, "--json keeps the single readings");

    // The same reading in another home of the client is another account.
    let day = root.join(".codex-b/sessions/2026/09/08");
    std::fs::create_dir_all(&day).expect("another Codex home");
    std::fs::write(
        day.join(format!("rollout-2026-09-08T09-00-00-{FOURTH_ID}.jsonl")),
        newest,
    )
    .expect("the same reading");
    let home = std::fs::canonicalize(root.join(".codex-b")).expect("the other home");
    std::fs::write(
        root.join("sessions/session-3/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=astrax\nharness_session.main={FOURTH_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            home.display()
        ),
    )
    .expect("a seat of the other home");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    let rows = text.lines().filter(|line| line.contains("codex (pro) "));
    assert_eq!(rows.count(), 2, "one row per home: {text}");
    assert!(text.contains("(session-3:lead)"), "{text}");
}

#[test]
fn malformed_hidden_rollout_keeps_read_error_visible_after_display_cap() {
    let root = rig("malformed-hidden");
    let fixture = include_bytes!("../fixtures/quota/codex-rollout.jsonl");
    add_codex_session(&root, "session-2", THIRD_ID, fixture);
    add_codex_session(&root, "session-3", FOURTH_ID, b"{broken}\n");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);

    let control = rig("malformed-control");
    add_codex_session(&control, "session-2", THIRD_ID, b"{broken}\n");
    let control_text = run_quota(&control);
    let _ = std::fs::remove_dir_all(&control);
    assert!(control_text.contains("read-error"), "{control_text}");
    assert!(!control_text.contains("+1 rollout"), "{control_text}");
    assert!(
        text.lines().any(|line| {
            line.contains("+1 rollout not shown")
                && line.contains("1 unreadable")
                && line.contains("read-error")
        }),
        "{text}"
    );
}

#[test]
fn claude_model_display_name_controls_never_reach_quota_stdout() {
    let root = rig("claude-controls");
    let escaped = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("Fable", "\\u001b[2J\\r\\n");
    std::fs::write(root.join(".claude.json"), escaped.as_bytes()).expect("escaped cache");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.chars().all(|ch| ch == '\n' || !ch.is_control()),
        "{text:?}"
    );
    assert_eq!(
        text.matches('\n').count(),
        include_str!("../fixtures/quota/expected.stdout")
            .matches('\n')
            .count(),
        "vendor newlines must not add renderer lines"
    );
    assert!(text.contains("weekly_scoped ???"), "{text:?}");
    assert!(!text.contains("[2J") && !text.contains('\r') && !text.contains('\u{1b}'));
}

#[test]
fn quoted_and_raw_env_assignments_read_the_same_custom_claude_home() {
    let root = rig("claude-profile-prefix");
    let old = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"));
    let default_cache = old
        .replace("[REDACTED]", "old-account")
        .replace("\"percent\": 66", "\"percent\": 11");
    let custom_cache = old
        .replace("[REDACTED]", "new-account")
        .replace("\"percent\": 66", "\"percent\": 77");
    std::fs::write(root.join(".claude.json"), default_cache.as_bytes()).expect("default cache");
    std::fs::create_dir_all(root.join(".claude-work")).expect("work cache dir");
    std::fs::write(
        root.join(".claude-work/.claude.json"),
        custom_cache.as_bytes(),
    )
    .expect("custom cache");
    std::fs::write(
        root.join("config"),
        "[profiles]\nquoted = env \"CLAUDE_CONFIG_DIR=$HOME/.claude-work\" claude\nraw = env CLAUDE_CONFIG_DIR=$HOME/.claude-work claude\n",
    )
    .expect("profile config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("quoted raw")
            && text.contains("claude · ~/.claude-work")
            && text.contains("77%"),
        "{text}"
    );
    assert!(!text.contains("11%"), "{text}");
}

#[test]
fn bare_quoted_assignment_is_an_unknown_command_not_a_home_prefix() {
    let root = rig("claude-bare-quoted");
    std::fs::write(
        root.join("config"),
        "[profiles]\ncontrol = \"CLAUDE_CONFIG_DIR=$HOME/.claude-work\" claude\n",
    )
    .expect("profile config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("control")
            && text.contains("unknown · unknown")
            && text.contains("unsupported"),
        "{text}"
    );
    assert!(!text.contains("66%") && !text.contains("77%"), "{text}");
}

#[test]
fn claude_account_switch_hides_mismatched_cached_usage() {
    let root = rig("claude-account-switch");
    let fixture = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"));
    let mismatch = fixture
        .replacen(
            "{\n",
            "{\n  \"oauthAccount\": {\"accountUuid\": \"new-account\"},\n",
            1,
        )
        .replace("[REDACTED]", "old-account")
        .replace("\"percent\": 66", "\"percent\": 11");
    let same = mismatch.replace("old-account", "new-account");
    std::fs::write(root.join(".claude.json"), same.as_bytes()).expect("same cache");
    let same_text = run_quota(&root);
    std::fs::write(root.join(".claude.json"), mismatch.as_bytes()).expect("mismatch cache");
    let mismatch_text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(same_text.contains("11%"), "{same_text}");
    assert!(!mismatch_text.contains("11%"), "{mismatch_text}");
    assert!(mismatch_text.contains("unknown"), "{mismatch_text}");
}

/// One of every `.rs` file in the crate, for a boundary that must see the whole
/// tree rather than the two files that happen to be under review.
///
/// Every failure here is LOUD. A directory that cannot be enumerated or a file
/// that cannot be read would otherwise read as a compliant one, which is the
/// one result this guard must never produce.
fn crate_sources() -> Vec<PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    let mut pending = vec![root.join("src"), root.join("tests")];
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|why| panic!("{} cannot be enumerated: {why}", dir.display()));
        for entry in entries {
            let entry = entry
                .unwrap_or_else(|why| panic!("{} has an unreadable entry: {why}", dir.display()));
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files
}

/// The declaration of one item, from its header to the line that closes it.
fn declaration_of(text: &str, header: &str) -> String {
    let start = text
        .find(header)
        .unwrap_or_else(|| panic!("{header} is no longer declared"));
    let rest = &text[start..];
    let end = rest.find("\n}").unwrap_or(rest.len());
    rest[..end].to_owned()
}

/// Where a file sits relative to the module that owns the quota boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Inside the `quota` tree. Rust privacy admits a descendant, and it cannot
    /// express "visible to the parent but not to a sibling", so here the guard
    /// below is the WHOLE enforcement. What it sees is the ENUMERATED list in
    /// [`reaches_past_boundary`] — a relative, imported or crate-qualified
    /// constructor, a literal of any of the three types, an inherent `impl` on
    /// the owner type, the threshold called relatively or crate-qualified or
    /// imported, and a write to any of the four private fields. Not covered,
    /// and these are ordinary Rust rather than anything devious: the UFCS
    /// `<super::Policy>::new(` form, `use super::Policy as P`, and
    /// `type P = super::Policy`. Closing those needs a parser, and growing one
    /// here would be a worse bargain than naming the limit.
    Child,
    /// Everywhere else. The items are private to `quota`, so the compiler
    /// refuses each reach; the guard watches the qualified spellings for a
    /// widening of that visibility, which is how they became reachable before.
    Outside,
}

/// Whether `text` reaches past the quota boundary, and by which spelling.
///
/// Needles are assembled from fragments so this file does not match itself, and
/// the DECLARATION of an item is not a reach: an occurrence introduced by
/// `struct`, `enum` or `union` is skipped, which is what keeps another module's
/// unrelated `Policy` or `Classified` out of the `Outside` scan.
fn reaches_past_boundary(text: &str, reach: Reach) -> Option<String> {
    let needles: Vec<(&str, String)> = match reach {
        Reach::Child => vec![
            ("a policy constructor", ["Policy", "::new("].concat()),
            ("a policy assembled", ["Policy", " {"].concat()),
            ("a reading assembled", ["Reading", " {"].concat()),
            ("a level bound by hand", ["Classified", " {"].concat()),
            ("the threshold", ["super::", "classify("].concat()),
            ("the threshold", ["quota::", "classify("].concat()),
            // A descendant can WRITE a private field too, so default-then-set
            // is the same reach as assembling the value outright.
            ("a declaration written", [".manual_resets", " ="].concat()),
            ("an account written", [".account", " ="].concat()),
            ("a level written", [".level", " ="].concat()),
            ("a held row written", [".reading", " ="].concat()),
        ],
        Reach::Outside => vec![
            ("a policy constructor", ["quota::", "Policy::new("].concat()),
            ("a policy assembled", ["quota::", "Policy {"].concat()),
            ("a reading assembled", ["quota::", "Reading {"].concat()),
            (
                "a level bound by hand",
                ["quota::", "Classified {"].concat(),
            ),
            ("the threshold", ["quota::", "classify("].concat()),
        ],
    };
    for (form, needle) in needles {
        let mut from = 0;
        while let Some(at) = text[from..].find(&needle) {
            let start = from + at;
            let introducer = text[..start].split_whitespace().next_back().unwrap_or("");
            let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
            let prefix = &text[line_start..start];
            // A brace that opens a FUNCTION BODY is not an assembled value, so
            // a signature naming one of these types as its return type passes.
            let signature = prefix.contains("->") || prefix.contains("fn ");
            if !matches!(introducer, "struct" | "enum" | "union") && !signature {
                return Some(format!("{form} ({needle})"));
            }
            from = start + needle.len();
        }
    }
    if reach == Reach::Child {
        for statement in use_statements(text) {
            if (statement.contains("super::") || statement.contains("quota::"))
                && statement
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|word| word == "classify")
            {
                return Some(format!("the threshold, imported ({statement})"));
            }
        }
    }
    None
}

/// Every `use` statement in one file, each flattened onto one line, because the
/// import that matters is routinely written across several.
fn use_statements(text: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("use ") {
        rest = &rest[at..];
        let end = rest.find(';').unwrap_or(rest.len());
        statements.push(rest[..end].split_whitespace().collect::<Vec<_>>().join(" "));
        rest = rest.get(end + 1..).unwrap_or("");
    }
    statements
}

/// The calibration samples, as data outside the scanned tree.
fn boundary_samples() -> Vec<(bool, Reach, String, String)> {
    let text = include_str!("../fixtures/quota/boundary-samples.txt");
    let mut samples: Vec<(bool, Reach, String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let marker = line
            .strip_prefix("catch ")
            .map(|rest| (true, rest))
            .or_else(|| line.strip_prefix("allow ").map(|rest| (false, rest)));
        if let Some((expected, rest)) = marker {
            let (scope, form) = rest
                .split_once(' ')
                .unwrap_or_else(|| panic!("a marker names no scope: {line}"));
            let reach = match scope {
                "child" => Reach::Child,
                "outside" => Reach::Outside,
                other => panic!("unknown scope {other}: {line}"),
            };
            samples.push((expected, reach, form.to_owned(), String::new()));
        } else if let Some(open) = samples.last_mut() {
            open.3.push_str(line);
            open.3.push('\n');
        } else {
            assert!(
                line.trim().is_empty(),
                "the sample file opens with a line belonging to no entry: {line}"
            );
        }
    }
    assert!(
        samples.len() >= 20,
        "the calibration lost samples: {}",
        samples.len()
    );
    samples
}

/// The quota boundary, asked of the tree rather than remembered.
///
/// The rule is that a LEVEL and the observation it was decided from cannot be
/// supplied separately, and that a policy cannot be assembled from a
/// declaration plus somebody's account facts. For every module OUTSIDE the
/// `quota` tree that is the COMPILER's answer: the constructors and the
/// threshold are private, the fields are private, and each renderer takes one
/// value. Inside the tree it is a CONVENTION, and this test is the whole of its
/// enforcement — Rust privacy admits a descendant, and it has no way to say
/// "visible to the parent but not to a sibling", so `quota::codex` and
/// `quota::claude` retain the access their parent has.
///
/// A guard nobody has proved is not a guard, so every shape it claims is
/// calibrated against `tests/fixtures/quota/boundary-samples.txt` before the
/// tree is scanned: each ENUMERATED spelling must trip it, and each benign form
/// must not. The list is bounded, not exhaustive — [`Reach::Child`] names the
/// three alias and UFCS forms it does not see, and they are normal Rust, so
/// this guard is a bounded convention and never a proof that no reach exists.
/// A compile-fail harness would prove the compiler half directly, but it needs
/// a dev-dependency, and adding one is a ruling rather than a commit.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "the path census stands beside the scan it counts"
)]
fn the_quota_surface_cannot_pair_a_level_with_an_observation_it_did_not_judge() {
    for (expected, reach, form, sample) in boundary_samples() {
        let found = reaches_past_boundary(&sample, reach);
        assert_eq!(
            found.is_some(),
            expected,
            "{reach:?} {form}: the guard answered {found:?} for\n{sample}"
        );
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let quota = std::fs::read_to_string(root.join("src/l3_services/quota.rs"))
        .expect("src/l3_services/quota.rs is read");
    let watchdog = crate::support::source_view::module_family(
        "src/l4_orchestration/watchdog_daemon.rs",
        false,
    );

    // A policy is CONSTRUCTED nowhere but inside the one file that reads a
    // scope. Private fields closed assignment only; this closes construction.
    assert!(
        !quota.contains("pub(crate) const fn new("),
        "the policy constructor is private to src/l3_services/quota.rs"
    );
    assert!(
        quota.contains("#[cfg(test)]\n    pub(crate) const fn for_tests("),
        "the only wider constructor exists in test builds alone, so a product \
         caller does not compile"
    );

    // No other FILE in the tree — descendant, sibling or test — spells one of
    // the enumerated reaches. The unit of this scan is a path on disk, which is
    // why the census below counts paths and says what that does not see.
    let mut seen = Vec::new();
    for path in crate_sources() {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        seen.push(name.clone());
        if name == "src/l3_services/quota.rs" {
            continue;
        }
        let reach = if name.starts_with("src/l3_services/quota/") {
            Reach::Child
        } else {
            Reach::Outside
        };
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|why| panic!("{name} cannot be read: {why}"));
        assert_eq!(
            reaches_past_boundary(&text, reach),
            None,
            "{name} reaches past the quota boundary"
        );
    }

    // An unseen file is not a compliant one, so the scan says what it saw — and
    // the descendants are the whole reason this guard exists.
    for required in [
        "src/l3_services/quota.rs",
        "src/l3_services/quota/agy.rs",
        "src/l3_services/quota/codex.rs",
        "src/l3_services/quota/claude.rs",
        "src/l3_services/quota/feed.rs",
        "src/l3_services/quota/pace.rs",
        "src/l3_services/quota/grok.rs",
        "src/l3_services/quota/view.rs",
        "src/l3_services/quota/go.rs",
        "src/l3_services/quota/copilot.rs",
        "src/l3_services/quota/muse.rs",
        "src/l3_services/quota/machine.rs",
        "src/l3_services/quota/window.rs",
        "src/l3_services/quota/advise.rs",
        "src/l3_services/quota/history.rs",
        "src/l3_services/quota/history/store.rs",
        "src/l3_services/quota/pace_history_spec.rs",
        "src/l3_services/quota/credits_spec.rs",
        "src/l3_services/quota/credits_api_spec.rs",
        "src/l3_services/quota/blocked_display_spec.rs",
        "src/l3_services/quota/clear_asker_spec.rs",
        "src/l4_orchestration/watchdog_daemon.rs",
        "tests/it/quota.rs",
    ] {
        assert!(
            seen.iter().any(|name| name == required),
            "{required} was never visited, so this guard proved nothing about it: {seen:?}"
        );
    }
    // A census of PHYSICAL PATHS under `src/l3_services/quota/`, and only that. A sixth
    // file there trips this and gets its own review (`pace.rs` was the third,
    // reviewed for exactly this: it judges through `Derived` and builds no
    // level; `grok.rs` the fourth: it reads one bounded log tail and builds no
    // level; `agy.rs` the fifth, a pure bytes-to-rows parser that builds no
    // level either; `view.rs` the sixth, a pure facts-to-lines renderer that
    // takes a level it never builds or reads and takes no pace; `feed.rs` the
    // seventh, a statusline/record parser that builds no level; `go.rs` the
    // eighth, a pure parser of the OpenCode Go usage answer and of ae's own
    // cache record of it, which builds no level; `muse.rs` the ninth, a pure
    // parser of Muse's `run.usage` allowance and of ae's own cache record of
    // it, which builds no level; `machine.rs` the tenth, a pure renderer of the
    // already-observed groups as one JSON document, which reads the judged
    // percentage through `Derived` and builds no level; `copilot.rs` the
    // eleventh, a pure optional-field quota parser that builds no level;
    // `history.rs` the twelfth, a pure wire grammar and fold with its own
    // policy facts record that builds no level, reading or quota policy;
    // `history/store.rs` the thirteenth, bounded history file I/O that builds
    // none of those quota values; `pace_history_spec.rs` the fourteenth, the
    // frozen #243 P2 acceptance spec of the history-fed PACE, a test-only
    // module that builds no policy, level or reading; `credits_spec.rs` and
    // `credits_api_spec.rs` the fifteenth and sixteenth, the frozen credits
    // acceptance specs, test-only modules that build policies and readings
    // only through `Policy::for_tests`, `Reading::of` and `Classified::first`,
    // the same constructors every caller uses; `blocked_display_spec.rs` and
    // `clear_asker_spec.rs` the seventeenth and eighteenth, quarantine2's
    // test-only pins of the blocked-scope display and the clear caller
    // verdict, which build no policy, level or reading; `window.rs` the
    // nineteenth, the window rules moved from auto reseat, which judge only
    // through `Reading::of` and `Classified::first`; `advise.rs` the
    // twentieth, the profile advice over stored groups, which judges through
    // `window::window` and `Derived` under the policy `Group::relieved_by`
    // answers and builds no policy, level or reading). Two
    // descendants it cannot see: a module written INLINE inside
    // `src/l3_services/quota.rs`, because the owner file is skipped whole, and a
    // `#[path]`-attributed module whose file lives outside this directory, which is scanned with the Outside needles and
    // leaves the count at six. Neither is a reach today; both would be a
    // reviewed change to the owner file rather than something a needle catches.
    assert_eq!(
        seen.iter()
            .filter(|name| name.starts_with("src/l3_services/quota/"))
            .count(),
        20,
        "the quota directory gained or lost a file, and each one needs the \
         child scan: {seen:?}"
    );
    assert!(
        seen.len() > 40,
        "the crate has more sources than this scan saw: {}",
        seen.len()
    );

    // The renderer takes a classified reading and nothing else: there is no
    // free-form state to pair with another observation's numbers.
    assert!(
        !quota.contains("state: &str"),
        "no advisory takes a state beside its reading"
    );

    // Nothing holds a level beside a reading, which is the pair that produced
    // the same defect twice.
    for header in ["struct QuotaTracked {", "struct QuotaReadout<'a> {"] {
        let block = declaration_of(&watchdog, header);
        assert!(
            !block.contains("level:"),
            "{header} still carries its own level: {block}"
        );
    }
}

/// The BLOCKER the shipped branch carried: two labels of the SAME tool that
/// each resolved NO source must not be joined. `source_key: None` records a
/// failure to resolve, not an absence of identity, so matching two of them
/// joins accounts on the absence of evidence — and then reconciles two
/// declarations as though one account had made them.
#[test]
fn two_same_tool_labels_that_proved_no_source_are_not_one_account() {
    let root = rig("sourceless-same-tool");
    std::fs::write(
        root.join("config"),
        concat!(
            "[clients]\n",
            "one = claude manual_resets=1\n",
            "two = claude manual_resets=0\n",
            "[profiles]\n",
            "p1 = one\n",
            "p2 = two\n",
        ),
    )
    .expect("sourceless config");
    // `home: None` leaves both labels without a resolvable Claude cache, so
    // both scopes carry `source_key: None` and identical hints.
    let text = run_quota_with_home(&root, None);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("claude · one, two").count(),
        0,
        "no source proved means no correlation: {text}"
    );
    assert!(
        text.contains("claude · one") && text.contains("claude · two"),
        "each label keeps its own row: {text}"
    );
    assert_eq!(
        text.matches("manual_resets declared as 0 and 1 for one scope")
            .count(),
        0,
        "two declarations are never reconciled as one account: {text}"
    );
}

/// The display consequence of the rule above, pinned rather than left to
/// surprise someone: an unsupported tool has NO quota source by construction,
/// so its labels can never prove one and each profile is its own row. One
/// row per profile is what ae can honestly say; grouping them again would be
/// a DISPLAY concept distinct from account identity, and that is not this.
#[test]
fn unsupported_tool_profiles_render_one_row_each() {
    let root = rig("unsupported-rows");
    std::fs::write(
        root.join("config"),
        concat!(
            "[profiles]\n",
            "muse46 = muse --model a\n",
            "musebuild = muse --build\n",
            "muse46-review = muse --review\n",
        ),
    )
    .expect("unsupported config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        text.matches("muse · ~/.config/muse").count(),
        3,
        "three profiles, three rows: {text}"
    );
    assert_eq!(
        text.matches("muse46 musebuild muse46-review").count(),
        0,
        "they are no longer presented as one account: {text}"
    );
    for profile in ["muse46", "musebuild", "muse46-review"] {
        assert!(
            text.lines()
                .any(|line| line.starts_with(profile) && line.contains("muse · ~/.config/muse")),
            "{profile} has its own row: {text}"
        );
    }
}

/// The declaration belongs to the `[clients]` ROW, so only that row's own
/// discovery may spend it. A profile pinning a different HOME reaches a
/// DIFFERENT account; letting it take the count because it was visited first
/// would grant headroom to an account the operator never declared against.
#[test]
fn a_declaration_is_spent_by_the_client_rows_own_scope_not_the_first_one_seen() {
    let root = rig("declaration-arbiter");
    let other = root.join("other");
    std::fs::create_dir_all(&other).expect("other operator home");
    let cache = String::from_utf8_lossy(include_bytes!("../fixtures/quota/claude-cache.json"))
        .replace("\"percent\": 66", "\"percent\": 40");
    std::fs::write(other.join(".claude.json"), cache.as_bytes()).expect("other cache");
    // No `config_home`, so HOME decides: one label, two real accounts.
    std::fs::write(
        root.join("config"),
        format!(
            "[clients]\ncc = claude manual_resets=1\n[profiles]\np = HOME={} cc\n",
            other.display()
        ),
    )
    .expect("arbiter config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    // The two accounts read 66% (operator home) and 40% (the pinned HOME), so
    // a misattributed count is visible in the number itself.
    assert!(
        text.contains("66%") && text.contains("40%"),
        "both accounts are present and distinct: {text}"
    );
    assert_eq!(
        text.matches("33% x1").count(),
        1,
        "the client row's own scope halves its own 66%: {text}"
    );
    assert_eq!(
        text.matches("20% x1").count(),
        0,
        "the pinned-HOME account never receives a count declared elsewhere: {text}"
    );
}

/// The THIRD instance of the same rule, in `add_recorded_codex_scopes`: two
/// retained Codex seats whose recorded homes failed to resolve FOR THE SAME
/// REASON were joined on that reason string. A matching reason is two failures
/// that read alike, not one identity — and joining them made every profile on
/// the row a candidate owner of every rollout under it.
#[test]
fn unknown_rollouts_failing_for_the_same_reason_are_not_one_scope() {
    let root = rig("unknown-rollout-reason");
    let ninety_one =
        String::from_utf8_lossy(include_bytes!("../fixtures/quota/codex-rollout.jsonl"))
            .replace("\"used_percent\":7.0", "\"used_percent\":91.0");
    std::fs::write(
        root.join(format!(
            ".codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{SECOND_ID}.jsonl"
        )),
        ninety_one.as_bytes(),
    )
    .expect("second rollout");
    // Both seats record an ABSENT config home, so both rollouts are Unknown
    // with the byte-identical reason "recorded config home is absent".
    std::fs::write(
        root.join("sessions/session/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=pa\nharness_session.main={FIRST_ID}\nagent_bin.main=codex\nconfig_home.main=absent\nseat.worker.0=rev\nprofile.worker.0=pb\nharness_session.worker.0={SECOND_ID}\nagent_bin.worker.0=codex\nconfig_home.worker.0=absent\n"
        ),
    )
    .expect("absent-home meta");
    std::fs::write(
        root.join("config"),
        "[profiles]\npa = codex --model astra\npb = codex --model sol\n",
    )
    .expect("config");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    // `pa pb` on the CONFIGURED `~/.codex` scope is a legitimate merge: both
    // profiles resolve to one proven source. The rows under test are the
    // unattributable ones, whose scope never resolved a home at all.
    let unattributable: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("codex · unknown"))
        .collect();
    assert_eq!(
        unattributable.len(),
        2,
        "each failed rollout keeps its own row: {text}"
    );
    assert!(
        !unattributable.iter().any(|line| line.contains("pa pb")),
        "a shared reason never gathers two seats onto one row: {unattributable:?}"
    );
    for profile in ["pa", "pb"] {
        assert_eq!(
            unattributable
                .iter()
                .filter(|line| line.starts_with(profile))
                .count(),
            1,
            "{profile} owns exactly one unattributable row: {text}"
        );
    }
    // Each row names its own seat, so neither rollout is offered the other's.
    assert!(
        text.contains("(session:lead)") && text.contains("(session:rev)"),
        "each row names the seat it stands for: {text}"
    );
}

/// A reported plan names the scope and changes no other cell: the plan-less
/// golden is the same table once the plan's own tokens are removed.
#[test]
fn a_reported_plan_names_the_scope_and_changes_no_number() {
    let root = rig("claude-plan");
    std::fs::write(
        root.join(".claude.json"),
        include_bytes!("../fixtures/quota/claude-plan.json"),
    )
    .expect("plan cache");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);

    assert!(text.contains("(reported 44m ago)"), "{text}");
    assert_eq!(
        text.matches("plan:").count(),
        1,
        "the custom home reports no plan"
    );

    let tokens = |text: &str| {
        text.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let mut got = tokens(&text);
    for word in "· plan: claude max 20x (reported 44m ago)".split_whitespace() {
        let at = got
            .iter()
            .position(|candidate| candidate.as_str() == word)
            .expect("the plan stands whole in the scope cell");
        got.remove(at);
    }
    got.sort_unstable();
    let mut plain = tokens(include_str!("../fixtures/quota/expected.stdout"));
    plain.sort_unstable();
    assert_eq!(got, plain, "a plan adds its label and no number");
}

/// The five named keys are the whole of the read: a sibling identity field is
/// never echoed, a field the gate refuses is dropped alone, and a file ae
/// refuses to finish reading names no plan at all.
#[test]
fn a_hostile_or_oversized_settings_file_yields_no_plan_and_no_sentinel() {
    let root = rig("claude-plan-hostile");
    let hostile = include_str!("../fixtures/quota/claude-plan.json")
        .replace(
            "\"organizationType\": \"claude_max\"",
            "\"organizationType\": \"claude max 20x\", \
             \"accountUuid\": \"SENTINEL-UUID-6f\", \
             \"emailAddress\": \"SENTINEL-EMAIL@example.invalid\", \
             \"organizationName\": \"SENTINEL ORGANIZATION\"",
        )
        .replace(
            "\"organizationRateLimitTier\": \"default_claude_max_20x\"",
            "\"organizationRateLimitTier\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"",
        )
        .replace(
            "\"accountUuid\": \"[REDACTED]\"",
            "\"accountUuid\": \"SENTINEL-UUID-6f\"",
        );
    std::fs::write(root.join(".claude.json"), hostile).expect("hostile cache");
    let text = run_quota(&root);
    assert_eq!(
        text,
        include_str!("../fixtures/quota/expected.stdout"),
        "nothing survives the gate, so the plan-less table stands"
    );
    for sentinel in ["SENTINEL", "claude max 20x", "plan:"] {
        assert!(!text.contains(sentinel), "{sentinel} in {text}");
    }

    let oversized = vec![b'{'; 4 * 1024 * 1024 + 1];
    std::fs::write(root.join(".claude.json"), oversized).expect("oversized cache");
    let text = run_quota(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(!text.contains("plan:"), "{text}");
    // A file past the cap fails the read outright; `truncated` is the budget's
    // word, not the cap's.
    assert!(text.contains("read-error"), "{text}");
}

#[path = "quota/quarantine2_tty_spec.rs"]
mod quarantine2_tty_spec;
