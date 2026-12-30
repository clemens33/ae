//! Usage transcript and pricing behavior over frozen hostile inputs.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixture setup crosses the filesystem boundary the product observes"
)]

use ae::usage::{
    Coverage, Inputs, Observation, SeatUsage, SessionInput, SessionUsage, Tokens, UsageTotal,
    claude, codex, prices,
};
use std::path::PathBuf;

const CLAUDE_ID: &str = "0199c0de-1234-4890-abcd-ef0123456789";
const RETIRED_ID: &str = "0199c0de-1234-4890-abcd-ef0123456790";
const CODEX_ID: &str = "01a08046-1974-7352-ade3-81a786200795";

fn rig(tag: &str) -> PathBuf {
    let root = super::cli::OwnedScratch::root("usage", tag).keep();
    std::fs::create_dir_all(root.join("sessions/live")).expect("session");
    root
}

#[test]
fn claude_streaming_duplicates_keep_greater_usage_and_subagent_usage_adds() {
    let main = claude::parse(include_bytes!("../fixtures/usage/claude-main.jsonl"));
    let subagent = claude::parse(include_bytes!("../fixtures/usage/claude-subagent.jsonl"));
    let parsed = claude::reduce(&main, &[subagent]);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].model, "claude-fable-5-1-20260901");
    let tokens = parsed[0].tokens;
    assert_eq!(
        [
            tokens.input,
            tokens.cache_write,
            tokens.cache_read,
            tokens.output
        ],
        [127, 20, 33, 42]
    );
    let hostile = claude::parse(
        br#"{"type":"assistant","message":{"id":"m","model":"bad\nmodel","usage":{"input_tokens":1}}}"#,
    );
    assert!(claude::reduce(&hostile, &[]).is_empty());
}

#[test]
fn codex_uses_last_cumulative_total_and_does_not_double_reasoning_output() {
    let parsed = codex::parse(
        include_bytes!("../fixtures/usage/codex-rollout.jsonl"),
        true,
    );
    assert_eq!(parsed.models, ["gpt-5.6-luna", "gpt-5.6-sol"]);
    assert!(parsed.has_token_count());
    assert!(parsed.approximate);
    assert_eq!(
        parsed.tokens,
        Tokens {
            input: 70,
            cache_write: 10,
            cache_read: 20,
            output: 40,
            ..Tokens::default()
        }
    );
    assert!(
        codex::parse(
            br#"{"type":"turn_context","payload":{"model":"bad\nmodel"}}"#,
            true
        )
        .models
        .is_empty()
    );
    let zero = codex::parse(
        br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":0,"output_tokens":0}}}}
"#,
        true,
    );
    assert!(zero.has_token_count());
    assert_eq!(zero.tokens, Tokens::default());
    assert!(
        !codex::parse(
            br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
            true,
        )
        .has_token_count()
    );
    assert!(
        !codex::parse(
            br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":null}}}
"#,
            true,
        )
        .has_token_count()
    );
    assert!(
        !codex::parse(
            br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{}}}}
"#,
            true,
        )
        .has_token_count()
    );
}

#[test]
fn codex_malformed_counters_never_become_zero_and_last_valid_survives() {
    let malformed = [
        r#"{"input_tokens":"10","output_tokens":2}"#,
        r#"{"input_tokens":10,"output_tokens":"2"}"#,
        r#"{"input_tokens":-10,"output_tokens":2}"#,
        r#"{"input_tokens":10,"output_tokens":-2}"#,
    ];
    for total in malformed {
        let rollout = concat!(
            r#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":TOTAL}}}"#,
            "\n"
        )
        .replace("TOTAL", total);
        let parsed = codex::parse(rollout.as_bytes(), true);
        assert!(
            !parsed.has_token_count(),
            "accepted malformed total: {total}"
        );
        assert!(
            parsed.malformed_token_count(),
            "lost malformed total: {total}"
        );
    }

    let valid_then_malformed = codex::parse(
        br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":11,"cached_input_tokens":2,"cache_write_input_tokens":1,"output_tokens":3}}}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":null}}}
"#,
        true,
    );
    assert!(valid_then_malformed.has_token_count());
    assert!(valid_then_malformed.malformed_token_count());
    assert_eq!(
        valid_then_malformed.tokens,
        Tokens {
            input: 8,
            cache_write: 1,
            cache_read: 2,
            output: 3,
            ..Tokens::default()
        }
    );
    assert!(valid_then_malformed.approximate);

    let root = rig("codex-malformed-counter");
    let store = root.join("codex");
    let path = store.join(format!(
        "sessions/2026/09/08/rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"
    ));
    std::fs::create_dir_all(store.join("sessions/2026/09/08")).expect("Codex day");
    std::fs::write(
        path,
        br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":null}}}
"#,
    )
    .expect("malformed rollout");
    std::fs::write(root.join("sessions/live/meta"), format!("schema=2\nseat.main=lead\nharness_session.main={CODEX_ID}\nagent_bin.main=codex\nconfig_home.main={}\n", store.display())).expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(
        observed.sessions[0].seats[0].coverage,
        Coverage::Unreadable("malformed token usage".to_owned())
    );
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bundled_prices_match_exact_named_aliases_and_unknown_stays_unpriced() {
    assert_eq!(
        prices::lookup("claude-opus-5").map(|p| p.output),
        Some(25_000_000)
    );
    assert_eq!(
        prices::lookup("claude-fable-5-1-20260901").map(|p| p.cache_read),
        Some(250_000)
    );
    assert_eq!(prices::lookup("claude-opus-5-preview"), None);
    assert_eq!(prices::lookup("claude-opus-5-2026090"), None);
    assert_eq!(prices::lookup("unlisted-model"), None);
    assert_eq!(
        prices::lookup("claude-fable-5").map(|p| p.cache_read),
        Some(1_000_000),
        "the pinned source deliberately differs from Fable 5.1"
    );
}

#[test]
fn bundled_gpt_6_2_rows_carry_the_pinned_litellm_list_prices() {
    // Expected values: litellm 89813239c4dadc032818ea0567bb13795ad5ee5c,
    // model_prices_and_context_window.json, base-tier input, cache creation,
    // cache read and output cost per token, scaled to micro-USD per million.
    assert_eq!(
        prices::lookup("gpt-6.2-sol"),
        Some(prices::Price {
            input: 2_000_000,
            cache_write: 2_500_000,
            cache_read: 100_000,
            output: 10_000_000,
        })
    );
    assert_eq!(
        prices::lookup("gpt-6.2-astra"),
        Some(prices::Price {
            input: 8_000_000,
            cache_write: 10_000_000,
            cache_read: 400_000,
            output: 40_000_000,
        })
    );
}

#[test]
fn claude_observer_streams_large_files_and_skips_an_overlong_line() {
    let root = rig("large-claude");
    let store = root.join("claude");
    std::fs::create_dir_all(store.join("projects/work")).expect("Claude project");
    let mut transcript = vec![b'x'; 4 * 1024 * 1024 + 1];
    transcript.push(b'\n');
    transcript.extend_from_slice(include_bytes!("../fixtures/usage/claude-main.jsonl"));
    std::fs::write(
        store.join(format!("projects/work/{CLAUDE_ID}.jsonl")),
        transcript,
    )
    .expect("large transcript");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!(
            "schema=2\nseat.main=lead\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main={}\n",
            store.display()
        ),
    )
    .expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats[0].coverage, Coverage::Truncated);
    assert_eq!(observed.sessions[0].seats[0].tokens.input, 120);
    assert!(observed.sessions[0].seats[0].approximate);
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn claude_large_valid_record_marks_partial_after_short_control() {
    let root = rig("large-valid-claude");
    let store = root.join("claude");
    let path = store.join(format!("projects/work/{CLAUDE_ID}.jsonl"));
    std::fs::create_dir_all(store.join("projects/work")).expect("Claude project");
    std::fs::write(
        &path,
        br#"{"type":"assistant","message":{"id":"small","model":"claude-fable-5-1-20260901","usage":{"input_tokens":3,"output_tokens":2}}}
"#,
    )
    .expect("short transcript");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!("schema=2\nseat.main=lead\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main={}\n", store.display()),
    ).expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let short = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(short.sessions[0].seats[0].coverage, Coverage::Read);
    assert!(!short.sessions[0].total.partial);
    let mut large = std::fs::read(&path).expect("short transcript read");
    large.extend_from_slice(format!("{{\"type\":\"assistant\",\"message\":{{\"id\":\"large\",\"model\":\"claude-fable-5-1-20260901\",\"usage\":{{\"input_tokens\":5}},\"padding\":\"{}\"}}}}\n", "x".repeat(1024 * 1024)).as_bytes());
    std::fs::write(path, large).expect("large transcript");
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let seat = &observed.sessions[0].seats[0];
    assert_eq!(seat.coverage, Coverage::Truncated);
    assert!(seat.approximate);
    assert_eq!(seat.tokens.input, 3);
    assert_eq!(seat.tokens.output, 2);
    assert_eq!(observed.sessions[0].total.tokens, seat.tokens);
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn codex_observer_unions_head_and_tail_models() {
    let root = rig("codex-head-tail");
    let store = root.join("codex");
    std::fs::create_dir_all(store.join("sessions/2026/09/08")).expect("Codex day");
    let mut rollout = vec![b'x'; 128 * 1024];
    rollout.extend_from_slice(
        br#"
{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
"#,
    );
    rollout.extend(std::iter::repeat_n(b'\n', 300 * 1024));
    rollout.extend_from_slice(
        br#"{"type":"turn_context","payload":{"model":"gpt-5.6-luna"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":10,"output_tokens":40,"reasoning_output_tokens":9}}}}
"#,
    );
    std::fs::write(
        store.join(format!(
            "sessions/2026/09/08/rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"
        )),
        rollout,
    )
    .expect("large rollout");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!(
            "schema=2\nseat.main=lead\nharness_session.main={CODEX_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            store.display()
        ),
    )
    .expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats[0].coverage, Coverage::Read);
    assert_eq!(observed.sessions[0].seats[0].model, "gpt-5.6-luna");
    assert_eq!(observed.sessions[0].seats[0].tokens.input, 70);
    assert!(observed.sessions[0].seats[0].usd_micro.is_some());
    assert!(observed.sessions[0].seats[0].approximate);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn codex_head_usage_requires_tail_evidence_after_short_control() {
    let root = rig("codex-head-no-tail-count");
    let store = root.join("codex");
    let path = store.join(format!(
        "sessions/2026/09/08/rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"
    ));
    std::fs::create_dir_all(store.join("sessions/2026/09/08")).expect("Codex day");
    let head = br#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":11,"cached_input_tokens":2,"cache_write_input_tokens":1,"output_tokens":3,"reasoning_output_tokens":1}}}}
"#;
    std::fs::write(&path, head).expect("short rollout");
    std::fs::write(root.join("sessions/live/meta"), format!("schema=2\nseat.main=lead\nharness_session.main={CODEX_ID}\nagent_bin.main=codex\nconfig_home.main={}\n", store.display())).expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let short = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(short.sessions[0].seats[0].coverage, Coverage::Read);
    assert!(short.sessions[0].seats[0].tokens.input > 0);
    let mut large = head.to_vec();
    while large.len() <= 512 * 1024 {
        large.extend_from_slice(
            br#"{"type":"event_msg","payload":{"type":"other"}}
"#,
        );
    }
    std::fs::write(path, large).expect("large rollout");
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats[0].coverage, Coverage::Truncated);
    assert_eq!(observed.sessions[0].seats[0].tokens, Tokens::default());
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_retire_events_collapse_without_making_totals_partial() {
    let root = rig("legacy-retire");
    std::fs::write(
        root.join("sessions/live/meta"),
        "schema=2\nseat.main=lead\nagent_bin.main=grok\n",
    )
    .expect("meta");
    std::fs::write(
        root.join("sessions/live/events.jsonl"),
        "{\"ts\":\"2026-09-10T09:00:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"aemenu1\"}\n\
         {\"ts\":\"2026-09-10T09:01:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"aemenu2\"}\n\
         {\"ts\":\"2026-09-10T09:02:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"aemenu3\"}\n",
    )
    .expect("legacy retire event");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats.len(), 1);
    assert!(!observed.sessions[0].total.partial);
    assert!(
        ae::usage::render(&observed, false)
            .contains("live  retired: 3 seats unlocated (legacy retire events)\n")
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_summary_and_identified_retire_keep_distinct_coverage() {
    let root = rig("mixed-retire");
    std::fs::write(
        root.join("sessions/live/meta"),
        "schema=2\nseat.main=lead\nagent_bin.main=grok\n",
    )
    .expect("meta");
    std::fs::write(
        root.join("sessions/live/events.jsonl"),
        include_bytes!("../fixtures/usage/retired-events.jsonl"),
    )
    .expect("retire events");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats.len(), 2);
    assert_eq!(observed.sessions[0].seats[1].seat, "identified (retired)");
    assert!(matches!(
        observed.sessions[0].seats[1].coverage,
        Coverage::Unreadable(_)
    ));
    assert!(observed.sessions[0].total.partial);
    let json = ae::usage::render(&observed, true);
    assert!(json.contains("\"legacy_retired_unlocated\":3"), "{json}");
    let _ = std::fs::remove_dir_all(root);
}

/// A retire summary carrying a `profile@client` spelling is not attributed:
/// the roster grammar admits no `@`, so the seat stays unlocated rather than
/// attributing spend to a profile that was never recorded.
#[test]
fn an_at_spelling_in_a_retire_summary_stays_unlocated() {
    let root = rig("at-retire");
    std::fs::write(
        root.join("sessions/live/meta"),
        "schema=2\nseat.main=lead\nagent_bin.main=claude\n",
    )
    .expect("meta");
    std::fs::write(
        root.join("sessions/live/events.jsonl"),
        format!(
            "{{\"ts\":\"2026-09-10T09:00:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"past\",\"ref\":\"{RETIRED_ID}\",\"target_slot\":\"spawned.1\",\"summary\":\"tool=claude profile=fablex@cc-work config_home={} config_home_base=\"}}\n",
            root.display()
        ),
    )
    .expect("retire event");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats.len(), 2);
    let seat = &observed.sessions[0].seats[1];
    assert_eq!(seat.seat, "past (retired)");
    assert_eq!(seat.tool, "?", "no attribution without a grammar profile");
    assert!(matches!(seat.coverage, Coverage::Unlocated));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn price_math_stays_integer_and_override_rows_refuse_malformed_text() {
    let price = prices::parse_override("1.25,2.5,0.125,10").expect("valid override");
    let tokens = Tokens {
        input: 1_000_000,
        cache_write: 1_000,
        cache_read: 10_000,
        output: 100,
        ..Tokens::default()
    };
    assert_eq!(prices::cost(tokens, price), Some(1_254_750));
    assert_eq!(
        prices::cost(
            Tokens {
                input: 1,
                ..Tokens::default()
            },
            prices::parse_override("0.5,0,0,0").expect("fractional override")
        ),
        Some(1),
        "half a micro-dollar rounds up"
    );
    assert_eq!(
        prices::cost(
            Tokens {
                input: 3,
                ..Tokens::default()
            },
            prices::parse_override("0.2,0,0,0").expect("tiny rate")
        ),
        Some(1),
        "tiny entries are summed before the one division"
    );
    assert_eq!(
        prices::cost(
            Tokens {
                input: u64::MAX,
                ..Tokens::default()
            },
            prices::parse_override("1,0,0,0").expect("unit override")
        ),
        Some(u64::MAX),
        "multiplication is wider than u64"
    );
    assert!(prices::parse_override("1,wat,3,4").is_err());
    assert!(prices::parse_row("sol = gpt-5.6-sol,1,2,3").is_err());
}

#[test]
fn observer_reads_each_supported_store_and_propagates_unsupported_coverage() {
    let root = rig("observe");
    let claude_home = root.join("claude home");
    let codex_home = root.join("codex-home");
    std::fs::create_dir_all(claude_home.join("projects/work")).expect("Claude project");
    std::fs::create_dir_all(codex_home.join("sessions/2026/09/08")).expect("Codex day");
    std::fs::write(
        claude_home.join(format!("projects/work/{CLAUDE_ID}.jsonl")),
        include_bytes!("../fixtures/usage/claude-main.jsonl"),
    )
    .expect("Claude transcript");
    std::fs::write(
        claude_home.join(format!("projects/work/{RETIRED_ID}.jsonl")),
        include_bytes!("../fixtures/usage/claude-subagent.jsonl"),
    )
    .expect("retired Claude transcript");
    std::fs::write(
        codex_home.join(format!(
            "sessions/2026/09/08/rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"
        )),
        String::from_utf8_lossy(include_bytes!("../fixtures/usage/codex-rollout.jsonl"))
            .replace("gpt-5.6-luna", "gpt-5.6-sol"),
    )
    .expect("Codex rollout");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=fable5\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main={}\nseat.worker.0=colead\nprofile.worker.0=sol\nharness_session.worker.0={CODEX_ID}\nagent_bin.worker.0=codex\nconfig_home.worker.0={}\nseat.spawned.0=other\nprofile.spawned.0=grok46\nagent_bin.spawned.0=grok\n",
            claude_home.display(),
            codex_home.display(),
        ),
    )
    .expect("meta");
    std::fs::write(
        root.join("sessions/live/events.jsonl"),
        format!(
            "{{\"ts\":\"2026-09-10T09:00:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"past\",\"ref\":\"{RETIRED_ID}\",\"target_slot\":\"spawned.1\",\"summary\":\"tool=claude profile=fable5 config_home={} config_home_base=\"}}\n{{\"ts\":\"2026-09-10T09:01:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"lost\",\"ref\":\"not-a-uuid\",\"target_slot\":\"spawned.2\",\"summary\":\"tool=claude profile=fable5 config_home={} config_home_base=\"}}\n",
            claude_home.display(),
            claude_home.display()
        ),
    )
    .expect("retire event");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let rows = &observed.sessions[0].seats;
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].coverage, Coverage::Read);
    assert_eq!(rows[0].tokens.input, 120);
    assert_eq!(rows[1].tokens.input, 70);
    assert!(rows[1].approximate);
    assert_eq!(rows[2].coverage, Coverage::Unsupported);
    assert_eq!(rows[3].seat, "past (retired)");
    assert!(rows[3].retired);
    assert_eq!(rows[3].coverage, Coverage::Read);
    assert_eq!(rows[4].seat, "lost (retired)");
    assert_eq!(rows[4].coverage, Coverage::Unlocated);
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn typed_unreadable_config_home_is_partial_and_never_falls_back() {
    let root = rig("typed-home");
    std::fs::create_dir_all(root.join(".claude/projects/work")).expect("tempting legacy default");
    std::fs::write(
        root.join(format!(".claude/projects/work/{CLAUDE_ID}.jsonl")),
        include_bytes!("../fixtures/usage/claude-main.jsonl"),
    )
    .expect("default transcript");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!("schema=2\nseat.main=lead\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main=unknown\n"),
    )
    .expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert!(matches!(
        observed.sessions[0].seats[0].coverage,
        Coverage::Unreadable(_)
    ));
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn implicit_claude_home_uses_the_recorded_store_not_its_base() {
    let root = rig("implicit-home");
    let base = root.join("base");
    let store = base.join(".claude");
    std::fs::create_dir_all(store.join("projects/work")).expect("recorded Claude store");
    std::fs::write(
        store.join(format!("projects/work/{CLAUDE_ID}.jsonl")),
        include_bytes!("../fixtures/usage/claude-main.jsonl"),
    )
    .expect("transcript");
    std::fs::write(
        root.join("sessions/live/meta"),
        format!(
            "schema=2\nseat.main=lead\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main=implicit:{}\nconfig_home_base.main={}\n",
            store.display(),
            base.display()
        ),
    )
    .expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(observed.sessions[0].seats[0].coverage, Coverage::Read);
    assert_eq!(observed.sessions[0].seats[0].tokens.input, 120);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn claude_intermediate_symlink_never_combines_outside_sidechain_usage() {
    let root = rig("claude-sidechain-symlink");
    let store = root.join("claude");
    let project = store.join("projects/work");
    let uuid_dir = project.join(CLAUDE_ID);
    let outside = root.join("outside");
    std::fs::create_dir_all(project.join(CLAUDE_ID).join("subagents")).expect("sidechain");
    std::fs::create_dir_all(outside.join("subagents")).expect("outside");
    std::fs::write(
        project.join(format!("{CLAUDE_ID}.jsonl")),
        include_bytes!("../fixtures/usage/claude-main.jsonl"),
    )
    .expect("parent");
    std::fs::write(uuid_dir.join("subagents/control.jsonl"), br#"{"type":"assistant","message":{"id":"control","model":"claude-fable-5-1-20260901","usage":{"input_tokens":7}}}
"#).expect("control");
    std::fs::write(outside.join("subagents/outside.jsonl"), br#"{"type":"assistant","message":{"id":"outside","model":"claude-fable-5-1-20260901","usage":{"input_tokens":999}}}
"#).expect("outside transcript");
    std::fs::write(root.join("sessions/live/meta"), format!("schema=2\nseat.main=lead\nharness_session.main={CLAUDE_ID}\nagent_bin.main=claude\nconfig_home.main={}\n", store.display())).expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let control = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert_eq!(control.sessions[0].seats[0].tokens.input, 127);
    std::fs::remove_dir_all(&uuid_dir).expect("replace UUID dir");
    std::os::unix::fs::symlink(&outside, &uuid_dir).expect("intermediate symlink");
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    assert!(matches!(
        observed.sessions[0].seats[0].coverage,
        Coverage::Unreadable(_)
    ));
    assert_eq!(observed.sessions[0].seats[0].tokens, Tokens::default());
    assert!(observed.sessions[0].total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn price_config_uses_alias_rows_and_refuses_duplicate_models() {
    let root = rig("prices");
    let good = root.join("good");
    std::fs::write(&good, "[prices]\nsol = gpt-5.6-sol,1.25,2.5,0.125,10\n").expect("config");
    assert_eq!(
        prices::read(Some(&good), None)
            .expect("valid prices")
            .price("gpt-5.6-sol")
            .map(|price| price.input),
        Some(1_250_000)
    );
    let duplicate = root.join("duplicate");
    std::fs::write(
        &duplicate,
        "[prices]\na = model-x,1,2,3,4\nb = model-x,4,3,2,1\n",
    )
    .expect("config");
    let error = prices::read(Some(&duplicate), None).expect_err("duplicate model refused");
    assert_eq!(error.exit_code(), 2);
    assert!(error.to_string().contains("both 'a' and 'b'"));
    assert!(prices::parse_row("x = bad\u{1b}model,1,2,3,4").is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn usage_arguments_and_live_selection_refuse_unknown_sessions() {
    let parsed =
        ae::usage::parse_args(&["beta".to_owned(), "--json".to_owned(), "alpha".to_owned()])
            .expect("valid usage arguments");
    assert!(parsed.json);
    assert_eq!(parsed.sessions, ["beta", "alpha"]);
    assert!(ae::usage::parse_args(&["--wat".to_owned()]).is_err());

    let live = vec![
        SessionInput {
            name: "alpha".to_owned(),
            path: "/sessions/alpha".into(),
        },
        SessionInput {
            name: "beta".to_owned(),
            path: "/sessions/beta".into(),
        },
    ];
    assert_eq!(
        ae::usage::select_sessions(&live, &parsed.sessions)
            .expect("both requested sessions are live")
            .iter()
            .map(|session| session.name.as_str())
            .collect::<Vec<_>>(),
        ["beta", "alpha"]
    );
    assert_eq!(
        ae::usage::select_sessions(&live, &["gone".to_owned()])
            .expect_err("unknown session is refused"),
        "gone"
    );
}

#[test]
fn usage_table_and_json_pin_partial_coverage() {
    let observation = Observation {
        sessions: vec![SessionUsage {
            name: "demo".to_owned(),
            seats: vec![
                SeatUsage {
                    seat: "lead".to_owned(),
                    slot: "main".to_owned(),
                    tool: "codex".to_owned(),
                    model: "gpt-5.6-sol".to_owned(),
                    tokens: Tokens {
                        input: 1_234_567,
                        cache_write: 89_000,
                        cache_read: 42,
                        output: 7_000,
                        ..Tokens::default()
                    },
                    usd_micro: Some(1_250_000),
                    observed_at: Some(1_788_858_540),
                    retired: false,
                    coverage: Coverage::Read,
                    approximate: false,
                    reason: None,
                },
                SeatUsage {
                    seat: "worker (retired)".to_owned(),
                    slot: "spawned.0".to_owned(),
                    tool: "claude".to_owned(),
                    model: "?".to_owned(),
                    tokens: Tokens::default(),
                    usd_micro: None,
                    observed_at: None,
                    retired: true,
                    coverage: Coverage::Unreadable("transcript not found".to_owned()),
                    approximate: false,
                    reason: Some("transcript not found".to_owned()),
                },
            ],
            total: UsageTotal {
                tokens: Tokens {
                    input: 1_234_567,
                    cache_write: 89_000,
                    cache_read: 42,
                    output: 7_000,
                    ..Tokens::default()
                },
                usd_micro: 1_250_000,
                partial: true,
            },
            retired_scan_truncated: false,
            legacy_retired_unlocated: 0,
            legacy_retired_names: Vec::new(),
            unmatched_births: Vec::new(),
            meta_scan_failure: None,
            retired_scan_failure: None,
        }],
        unpriced: Vec::new(),
        now: 1_788_858_600,
    };
    assert_eq!(
        ae::usage::render(&observation, false),
        include_str!("../fixtures/usage/expected.stdout")
    );
    let json = ae::usage::render(&observation, true);
    assert!(json.contains("\"coverage\":\"unreadable\""), "{json}");
    assert!(
        json.contains("\"coverage_reason\":\"transcript not found\""),
        "{json}"
    );
    assert!(json.contains("\"input_tokens\":1234567"), "{json}");
    assert!(json.contains("\"usd_micro\":1250000"), "{json}");
    assert!(json.contains("\"partial\":true"), "{json}");
}

#[test]
fn public_usage_names_an_unknown_live_session_and_refuses_bad_prices() {
    let root = rig("public-errors");
    let unknown = crate::cli::ae()
        .env("HOME", &root)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .current_dir(&root)
        .args(["usage", "gone"])
        .output()
        .expect("usage command");
    assert_eq!(unknown.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("live session not found: gone"),
        "{}",
        String::from_utf8_lossy(&unknown.stderr)
    );

    std::fs::write(
        root.join("config"),
        "[prices]\na = same,1,2,3,4\nb = same,4,3,2,1\n",
    )
    .expect("malformed selected config");
    let malformed = crate::cli::ae()
        .env("HOME", &root)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .current_dir(&root)
        .arg("usage")
        .output()
        .expect("usage command");
    assert_eq!(malformed.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&malformed.stderr).contains("both 'a' and 'b'"),
        "{}",
        String::from_utf8_lossy(&malformed.stderr)
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn usage_helper_reads_only_its_own_session() {
    let root = rig("helper");
    std::fs::write(root.join("config"), "[workspace]\nmain = lead\n").expect("global config");
    std::fs::write(
        root.join("sessions/live/meta"),
        "schema=2\nsession=live\nseat.main=lead\nprofile.main=grok46\nagent_bin.main=grok\n",
    )
    .expect("session meta");
    let before = crate::cli::byte_tree(&root);
    let output = crate::cli::ae()
        .env("HOME", &root)
        .env("AE_HOME", &root)
        .env("CONFIG_FILE", root.join("config"))
        .current_dir(&root)
        .args([
            "_usage",
            root.join("sessions/live").to_str().expect("session path"),
        ])
        .output()
        .expect("usage helper");
    assert!(output.status.success(), "{:?}", output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line
            .split_whitespace()
            .take(5)
            .eq(["live", "lead", "grok", "n/a", "n/a"])),
        "{stdout}"
    );
    assert_eq!(crate::cli::byte_tree(&root), before, "helper wrote state");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_large_events_journal_is_streamed_and_still_names_its_retirements() {
    use std::io::{Seek, SeekFrom, Write};
    let root = rig("events-large");
    std::fs::write(
        root.join("sessions/live/meta"),
        "schema=2\nseat.main=other\nagent_bin.main=grok\n",
    )
    .expect("meta");
    // A 300 MiB hole (one row far over the row cap), then one retire row: the
    // journal is well past any size the old whole read held, and the row after
    // the hole still names its seat. A sparse file costs no disk.
    let mut events =
        std::fs::File::create(root.join("sessions/live/events.jsonl")).expect("events");
    events.set_len(300 * 1024 * 1024).expect("sparse journal");
    events.seek(SeekFrom::End(0)).expect("seek to the end");
    write!(
        events,
        "\n{{\"ts\":\"2026-09-10T09:00:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"past\",\"ref\":\"{RETIRED_ID}\",\"target_slot\":\"spawned.1\",\"summary\":\"tool=grok profile=grok46 config_home= config_home_base=\"}}\n"
    )
    .expect("retire row");
    drop(events);
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: root.join("sessions/live"),
    }];
    let observed = ae::usage::observe(&Inputs {
        home: Some(&root),
        sessions: &sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let session = &observed.sessions[0];
    assert!(!session.retired_scan_truncated);
    assert!(
        session
            .seats
            .iter()
            .any(|seat| seat.seat == "past (retired)")
    );
    assert_eq!(
        session.retired_scan_failure.as_deref(),
        Some("1 journal row over the 64 KiB row cap was skipped")
    );
    assert!(session.total.partial);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn meta_and_events_read_failures_are_visible_and_partial_but_missing_events_are_not() {
    let meta_root = rig("meta-read-failure");
    std::fs::create_dir_all(meta_root.join("sessions/live/meta")).expect("invalid meta directory");
    std::fs::write(
        meta_root.join("sessions/live/events.jsonl"),
        format!(
            "{{\"ts\":\"2026-09-10T09:00:00Z\",\"actor\":\"lead\",\"action\":\"retire\",\"target\":\"past\",\"ref\":\"{RETIRED_ID}\",\"target_slot\":\"spawned.1\",\"summary\":\"tool=grok profile=grok46 config_home= config_home_base=\"}}\n"
        ),
    )
    .expect("retire event");
    let meta_sessions = [SessionInput {
        name: "live".to_owned(),
        path: meta_root.join("sessions/live"),
    }];
    let meta_observed = ae::usage::observe(&Inputs {
        home: Some(&meta_root),
        sessions: &meta_sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let meta_table = ae::usage::render(&meta_observed, false);
    assert!(meta_observed.sessions[0].total.partial);
    assert!(meta_observed.sessions[0].meta_scan_failure.is_some());
    assert!(
        meta_table.contains("live  seats: unread (session meta scan failed:"),
        "{meta_table}"
    );
    assert!(
        ae::usage::render(&meta_observed, true).contains("\"meta_scan_failure\":"),
        "meta failure missing from JSON"
    );

    let events_root = rig("events-read-failure");
    std::fs::write(
        events_root.join("sessions/live/meta"),
        "schema=2\nseat.main=other\nagent_bin.main=grok\n",
    )
    .expect("meta");
    std::fs::create_dir_all(events_root.join("sessions/live/events.jsonl"))
        .expect("invalid events directory");
    let events_sessions = [SessionInput {
        name: "live".to_owned(),
        path: events_root.join("sessions/live"),
    }];
    let events_observed = ae::usage::observe(&Inputs {
        home: Some(&events_root),
        sessions: &events_sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let events_table = ae::usage::render(&events_observed, false);
    assert!(events_observed.sessions[0].total.partial);
    assert!(events_observed.sessions[0].retired_scan_failure.is_some());
    assert!(
        events_table.contains("live  retired seats: unread (events scan failed:"),
        "{events_table}"
    );
    assert!(
        ae::usage::render(&events_observed, true).contains("\"retired_scan_failure\":"),
        "events failure missing from JSON"
    );

    let missing_root = rig("events-missing");
    std::fs::write(
        missing_root.join("sessions/live/meta"),
        "schema=2\nseat.main=other\nagent_bin.main=grok\n",
    )
    .expect("meta");
    let missing_sessions = [SessionInput {
        name: "live".to_owned(),
        path: missing_root.join("sessions/live"),
    }];
    let missing_observed = ae::usage::observe(&Inputs {
        home: Some(&missing_root),
        sessions: &missing_sessions,
        prices: &prices::Book::default(),
        now: 1_788_858_600,
    });
    let missing_table = ae::usage::render(&missing_observed, false);
    assert!(!missing_observed.sessions[0].total.partial);
    assert!(missing_observed.sessions[0].retired_scan_failure.is_none());
    assert!(!missing_table.contains("scan failed"), "{missing_table}");

    let _ = std::fs::remove_dir_all(meta_root);
    let _ = std::fs::remove_dir_all(events_root);
    let _ = std::fs::remove_dir_all(missing_root);
}

/// #246 `ae usage --hourly`, frozen acceptance spec (usagehour-nav). Every oracle
/// is a hand sum over the synthetic transcripts written here, never the reducer.
/// Clock 2026-09-08T12:30:00Z: the six buckets are 07:00 … 12:00 (open).
mod hourly_spec {
    use super::{CLAUDE_ID, CODEX_ID, RETIRED_ID, SessionInput, rig};
    use ae::json::Value;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};

    const NOW: i64 = 1_788_870_600;
    const OLDEST: i64 = 1_788_850_800;
    const MIB: u64 = 1024 * 1024;
    const DEFAULT_HELPER: &str =
        "session  seat   tool  model  in   cache-w  cache-r  out  usd   age
live     lead   grok  n/a    n/a  n/a      n/a      n/a  n/a   n/a
live     total  -     -      0    0        0        0    0.00  -
fleet    total  -     -      0    0        0        0    0.00  -
";
    const DEFAULT_JSON: &str = r#""sessions":[],"fleet_input_tokens":0,"fleet_cache_write_tokens":0,"fleet_cache_read_tokens":0,"fleet_output_tokens":0,"fleet_usd_micro":0,"fleet_partial":false,"unpriced":[]}"#;
    const ASSISTANT: &str = r#"{"type":"assistant",@"requestId":"req-$0","message":{"id":"$0","model":"claude-fable-5-1","usage":{"input_tokens":$2,"cache_creation_input_tokens":$3,"cache_read_input_tokens":$4,"output_tokens":$5}}}"#;
    const COUNTER: &str = r#"{@"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":$1,"cached_input_tokens":$2,"output_tokens":$3,"reasoning_output_tokens":$3,"total_tokens":$7},"last_token_usage":{"input_tokens":$4,"cached_input_tokens":$5,"output_tokens":$6,"reasoning_output_tokens":$6,"total_tokens":$8}}}}"#;
    const MARK: &str = r#"{@"type":"$0","payload":{"model":"gpt-6.1-sol"},"message":{"role":"user","content":"go"}}"#;

    /// Fixture rows, one record each. Claude `id stamp input cache_write cache_read
    /// output`; Codex `stamp input cached output last_input last_cached last_output`
    /// (input includes cached; reasoning = output, so adding it is caught);
    /// `user|turn_context stamp`; `-` = no stamp; any other row is copied verbatim.
    fn rows(text: &str) -> String {
        let mut out = String::new();
        for row in text.lines().map(str::trim).filter(|row| !row.is_empty()) {
            let mut words: Vec<String> = row.split(' ').map(str::to_owned).collect();
            let number = |word: &String| word.parse::<u64>().expect("count");
            let (template, at) = match words.len() {
                6 => (ASSISTANT, 1),
                7 => {
                    let total = number(&words[1]) + number(&words[3]);
                    let last = number(&words[4]) + number(&words[6]);
                    words.extend([total.to_string(), last.to_string()]);
                    (COUNTER, 0)
                }
                2 if words[0] == "user" || words[0] == "turn_context" => (MARK, 1),
                _ => (row, usize::MAX),
            };
            let stamp = match words.get(at) {
                Some(at) if at != "-" => format!(r#""timestamp":"2026-09-08T{at}","#),
                _ => String::new(),
            };
            let mut record = template.replacen('@', &stamp, 1);
            for (index, word) in words.iter().enumerate().filter(|_| at != usize::MAX) {
                record = record.replace(&format!("${index}"), word);
            }
            out += &record;
            out.push('\n');
        }
        out
    }

    /// A 2 MiB but valid record: no line cap applies to an in-memory tail.
    fn padded(record: &str) -> String {
        let pad = format!(r#"{{"pad":"{}","#, "a".repeat(2 * 1024 * 1024));
        record.replacen('{', &pad, 1)
    }

    fn id(n: u8) -> String {
        format!("0199c0de-1234-4890-abcd-ef01234567{n:02x}")
    }

    fn world(tag: &str) -> PathBuf {
        let root = rig(tag);
        std::fs::create_dir_all(root.join("claude/projects/work")).expect("Claude store");
        std::fs::create_dir_all(root.join("codex/sessions/2026/09/08")).expect("Codex day");
        root
    }

    fn claude_file(root: &Path, id: &str) -> PathBuf {
        root.join(format!("claude/projects/work/{id}.jsonl"))
    }

    fn codex_file(root: &Path, id: &str) -> PathBuf {
        root.join(format!(
            "codex/sessions/2026/09/08/rollout-2026-09-08T09-00-00-{id}.jsonl"
        ))
    }

    fn seat(root: &Path, slot: &str, name: &str, bin: &str, id: &str) -> String {
        let home = root
            .join(if bin == "codex" { "codex" } else { "claude" })
            .display()
            .to_string();
        format!(
            "seat.{slot}={name}\nprofile.{slot}=p\nharness_session.{slot}={id}\nagent_bin.{slot}={bin}\nconfig_home.{slot}={home}\n"
        )
    }

    fn write(path: &Path, body: &str) {
        std::fs::write(path, body).expect("fixture");
    }

    /// `head`, a NUL hole, then a newline and `tail` as the last bytes: a 64 MiB
    /// tail read starts inside the hole, so only `tail` can be seen.
    fn sparse(path: &Path, head: &str, hole: u64, tail: &str) {
        write(path, head);
        let file = std::fs::OpenOptions::new().append(true).open(path);
        let mut file = file.expect("append");
        let len = u64::try_from(head.len()).expect("head") + hole;
        file.set_len(len).expect("hole");
        file.write_all(format!("\n{tail}").as_bytes())
            .expect("tail");
    }

    fn observe(root: &Path, seats: &str) -> (Vec<Value>, String) {
        let meta = format!("schema=2\n{seats}");
        write(&root.join("sessions/live/meta"), &meta);
        let path = root.join("sessions/live");
        let sessions = [SessionInput {
            name: "live".to_owned(),
            path,
        }];
        let inputs = ae::usage::HourlyInputs {
            home: Some(root),
            sessions: &sessions,
            now: NOW,
        };
        let observed = ae::usage::observe_hourly(&inputs);
        let table = ae::usage::hourly::render(&observed, false);
        let json = ae::usage::hourly::render(&observed, true);
        let wide = table.lines().any(|line| line.chars().count() > 100);
        assert!(!wide, "{table}");
        assert!(!format!("{table}{json}").contains("usd"), "{json}");
        let json = ae::json::parse(&json).expect("hourly JSON");
        assert_eq!(num(json.get("as_of")), u64::try_from(NOW).ok());
        let open = u64::try_from(OLDEST + 5 * 3600).ok();
        assert_eq!(num(json.get("open_hour")), open);
        let _ = list(json.get("exclusions"));
        let session = &list(json.get("sessions"))[0];
        assert_eq!(session.get_str("name"), Some("live"));
        (list(session.get("seats")).to_vec(), table)
    }

    fn list(value: Option<&Value>) -> &[Value] {
        let Some(Value::Arr(items)) = value else {
            panic!("not an array: {value:?}")
        };
        items
    }

    fn num(value: Option<&Value>) -> Option<u64> {
        let Some(Value::Num(number)) = value else {
            return None;
        };
        u64::try_from(*number).ok()
    }

    fn named<'a>(seats: &'a [Value], name: &str) -> &'a Value {
        let hit = |seat: &&Value| seat.get_str("seat").is_some_and(|s| s.starts_with(name));
        let found = seats.iter().find(hit);
        found.unwrap_or_else(|| panic!("no {name} seat in {seats:?}"))
    }

    /// Each hour as the oracle spells it — `n` complete, `n+?` partial, `?`
    /// nothing known, `~` approximate — after checking the JSON contract, which
    /// makes every Codex hour approximate.
    fn cells(seat: &Value) -> String {
        let hours = list(seat.get("hours"));
        assert_eq!(hours.len(), 6, "{seat:?}");
        let tool = seat.get_str("tool");
        let ids = seat.get_str("slot").is_some() && matches!(tool, Some("claude" | "codex"));
        let flag = matches!(seat.get("retired"), Some(Value::Bool(_)));
        let counts = num(seat.get("unbucketed_tokens")).and(num(seat.get("predecessors_not_read")));
        let reason = seat.get("coverage_reason").is_some();
        assert!(ids && flag && reason && counts.is_some(), "{seat:?}");
        let mut out = Vec::new();
        for (index, hour) in (0_i64..).zip(hours) {
            let start = u64::try_from(OLDEST + index * 3600).ok();
            assert_eq!(num(hour.get("start")), start);
            assert_eq!(hour.get("open"), Some(&Value::Bool(index == 5)));
            let coded = |code: Option<&str>| CODES.contains(&format!(" {} ", code.unwrap_or("-")));
            let reasons = list(hour.get("reasons"));
            assert!(reasons.iter().map(Value::as_str).all(coded), "{seat:?}");
            let known = num(hour.get("known_tokens")).expect("known_tokens");
            assert!(matches!(hour.get("approximate"), Some(Value::Bool(_))));
            let approximate = hour.get("approximate") == Some(&Value::Bool(true));
            assert!(approximate || tool != Some("codex"), "{seat:?}");
            let tilde = ["", "~"][usize::from(approximate)];
            out.push(match (hour.get_str("coverage"), hour.get("tokens")) {
                (Some("complete"), tokens) if num(tokens) == Some(known) => {
                    format!("{known}{tilde}")
                }
                (Some("partial"), Some(Value::Null)) if known > 0 => format!("{known}{tilde}+?"),
                (Some("unknown"), Some(Value::Null)) if known == 0 => "?".to_owned(),
                other => panic!("hour {index} breaks the coverage contract: {other:?} {known}"),
            });
        }
        out.join(" ")
    }

    fn row(table: &str, label: &str) -> String {
        let first = |line: &&str| line.split_whitespace().next() == Some(label);
        let line = table.lines().find(first);
        let line = line.unwrap_or_else(|| panic!("no {label} in\n{table}"));
        let words: Vec<_> = line.split_whitespace().skip(1).collect();
        words.join(" ")
    }

    const UNKNOWN: &str = "? ? ? ? ? ?";
    const CODES: &str = " before_tail gap future budget unreadable conflict unbucketed ";

    // Catches: mtime/local zone/rolling window/.999999 up/+02:00 ignored/future
    // counted; snapshots summed, equal repeat moved, vector conflict hidden, replay
    // recharged; unstamped guessed; id-less summed; 1 MiB cap; whole-window taint.
    #[test]
    fn claude_whole_files_bucket_by_utc_stamp_once_per_request() {
        let root = world("hourly-claude");
        let clock = rows(
            "a 11:59:59.999999Z 1 0 0 0
            b 12:00:00Z 2 0 0 0
            c 12:30:00+02:00 0 4 0 0
            d 09:00:00.5Z 0 0 8 0
            e 12:30:01Z 16 0 0 0
            f 06:59:59Z 32 0 0 0
            g 12:30:00.9Z 0 0 0 64",
        );
        let snapshots = rows(
            "grow 10:59:50Z 100 0 0 0
            rep 09:59:59Z 10 5 5 10
            grow 11:00:10Z 150 0 0 0
            rep 10:00:01Z 10 5 5 10
            late 08:00:30Z 7 0 0 0
            late 07:59:50Z 7 0 0 0
            tie 09:10:00Z 5 0 0 0
            tie 09:20:00Z 0 5 0 0",
        );
        let unstamped = rows("t 10:10:00Z 5 0 0 0\nu - 9 0 0 0");
        let in_flight =
            r#"{"type":"assistant","timestamp":"2026-09-08T12:10:00Z","message":{"id":"z""#;
        let malformed = rows("p 08:10:00Z 1 0 0 0\n{not json\nq 09:20:00Z 2 0 0 0")
            + &padded(&rows("big 10:30:00Z 8 0 0 0"))
            + &rows("r 11:10:00Z 4 0 0 0")
            + in_flight;
        let anonymous = rows("x 10:30:00Z 50 0 0 0").replace(r#""id":"x","#, "")
            + &rows("v 10:40:00Z 60 0 0 0").replace(r#""requestId":"req-v","#, "");
        let noid = rows("k 10:10:00Z 1 0 0 0") + &anonymous + &rows("m 10:50:00Z 2 0 0 0");
        let mut roster = String::new();
        let bodies = [
            ("clock", clock),
            ("snapshots", snapshots),
            ("unstamped", unstamped),
            ("malformed", malformed),
            ("noid", noid),
        ];
        for (n, (name, body)) in (0xa0..).zip(bodies) {
            write(&claude_file(&root, &id(n)), &body);
            let slot = format!("spawned.{}", n - 0xa0);
            roster += &seat(&root, &slot, name, "claude", &id(n));
        }
        let subagents = root.join(format!("claude/projects/work/{}/subagents", id(0xa1)));
        std::fs::create_dir_all(&subagents).expect("subagents");
        let side = rows("side 11:30:00Z 0 0 0 3\nrep 10:00:01Z 10 5 5 10");
        write(&subagents.join("agent-1.jsonl"), &side);
        let (seats, table) = observe(&root, &roster);
        let clock = named(&seats, "clock");
        assert_eq!(cells(clock), "0 0 8 4 1 66+?");
        let reasons = list(list(clock.get("hours"))[5].get("reasons"));
        assert!(reasons.contains(&Value::str("future")), "{reasons:?}");
        assert_eq!(row(&table, "live:clock"), "0 0 8 4 1 66+?");
        assert!(table.contains("UTC"), "{table}");
        let now = table.lines().any(|line| line.trim_end().ends_with(" now"));
        assert!(now, "{table}");
        assert_eq!(cells(named(&seats, "snapshots")), "7 0 35~ 0 153 0");
        let unstamped = named(&seats, "unstamped");
        assert_eq!(cells(unstamped), "0 0 0 5+? ? ?");
        assert_eq!(num(unstamped.get("unbucketed_tokens")), Some(9));
        assert!(table.contains("unbucketed"), "{table}");
        assert_eq!(cells(named(&seats, "malformed")), "0 1+? 2+? 8 4 0");
        assert_eq!(cells(named(&seats, "noid")), "0 0 0 3+? 0 0");
        let _ = std::fs::remove_dir_all(root);
    }

    // Catches: a read past the 64 MiB tail, a cut first record consumed, a 16 MiB refusal,
    // absent history as 0, a G=600 off-by-one per tool, a turn_context witness, a lifetime charge.
    #[test]
    fn tails_are_complete_only_behind_the_witness_and_codex_baselines() {
        let root = world("hourly-tails");
        // The 64 MiB tail starts on the `{` of `trap`: a valid record whose line
        // began one byte earlier, so it must be skipped as a partial first line.
        let cut = |path: &Path, trap: &str, tail: &str| {
            let hole = 64 * MIB - u64::try_from(trap.len() + 1 + tail.len()).expect("len");
            sparse(path, &format!("a{trap}"), hole, tail);
        };
        let codex = |n: u8| format!("01a08046-1974-7352-ade3-81a7862007a{n}");
        let trap = rows("old 08:20:00Z 1000 0 0 0");
        let counter = rows("08:20:00Z 800 0 0 800 0 0");
        for (n, witness) in [(0, "08:50:00Z"), (1, "08:50:01Z")] {
            let tail = format!("user {witness}\nin 09:10:00Z 5 0 0 0\non 11:00:00Z 7 0 0 0");
            cut(&claude_file(&root, &id(0xa0 + n)), &trap, &rows(&tail));
            let chain = format!("{witness} 900 0 0 40 0 0\n09:10:00Z 905 0 0 5 0 0");
            let chain = rows(&format!("{chain}\n11:00:00Z 912 0 0 7 0 0"));
            cut(&codex_file(&root, &codex(n)), &counter, &chain);
        }
        let tail =
            rows("turn_context 08:40:00Z\n09:20:00Z 900 0 100 40 0 0\n10:10:00Z 930 0 110 30 0 10");
        let head = rows("08:00:00Z 5000 0 0 5000 0 0");
        sparse(&codex_file(&root, CODEX_ID), &head, 64 * MIB, &tail);
        let roster = seat(&root, "main", "exact", "claude", &id(0xa0))
            + &seat(&root, "worker.0", "baseline", "codex", CODEX_ID)
            + &seat(&root, "spawned.0", "short", "claude", &id(0xa1))
            + &seat(&root, "spawned.1", "cexact", "codex", &codex(0))
            + &seat(&root, "spawned.2", "cshort", "codex", &codex(1));
        let (seats, _) = observe(&root, &roster);
        assert_eq!(cells(named(&seats, "exact")), "? ? 5 0 7 0");
        assert_eq!(cells(named(&seats, "short")), "? ? 5+? 0 7 0");
        assert_eq!(cells(named(&seats, "cexact")), "? ? 5~ 0~ 7~ 0~");
        assert_eq!(cells(named(&seats, "cshort")), "? ? 5~+? 0~ 7~ 0~");
        assert_eq!(cells(named(&seats, "baseline")), "? ? ? 40~ 0~ 0~");
        let _ = std::fs::remove_dir_all(root);
    }

    // Catches: summed counters/last_usage, reasoning or cache twice, a clamped or
    // unmarked reset; inherited baseline charged, unstamped swept, malformed read as
    // 0, non-counter lines tainting, width or spelling drift past 1e9.
    #[test]
    fn codex_charges_counter_deltas_to_receipt_hours_and_names_gaps() {
        let root = world("hourly-codex");
        let chain = rows(
            "turn_context 09:00:00Z
            09:10:00Z 60 20 40 60 20 40
            10:20:00Z 80 20 60 20 0 20
            10:30:00Z 80 20 60 20 0 20
            11:40:00Z 900 20 140 820 0 80
            11:45:00Z 15 0 5 15 0 5
            12:10:00Z 35 0 15 20 0 10",
        );
        write(&codex_file(&root, CODEX_ID), &chain);
        let gaps_id = "01a08046-1974-7352-ade3-81a786200796";
        let overlong =
            r#"{"timestamp":"2026-09-08T12:05:00Z","type":"response_item","payload":{}}"#;
        let gaps = rows(
            r#"09:10:00Z 900000000 0 100000000 40 0 0
            - 980000000 0 120000000 40 0 0
            10:30:00Z 1020000000 0 130000000 40 0 0
            {"timestamp":"2026-09-08T11:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":"x","output_tokens":1}}}}
            11:20:00Z 1060000000 0 140000000 40 0 0
            {garbage"#,
        ) + &padded(overlong)
            + "\n"
            + &rows(
                "12:10:00Z 1110000000 0 150000000 40 0 0\n12:20:00Z 3100000000 0 160000000 40 0 0",
            );
        write(&codex_file(&root, gaps_id), &gaps);
        let long = "seat-name-of-twenty-seven-c";
        let roster = seat(&root, "worker.0", "colead", "codex", CODEX_ID)
            + &seat(&root, "spawned.0", long, "codex", gaps_id);
        let (seats, table) = observe(&root, &roster);
        let chain = named(&seats, "colead");
        assert_eq!(cells(chain), "0~ 0~ 100~ 40~ 900~+? 30~");
        assert_eq!(row(&table, "live:colead"), "0~ 0~ 100~ 40~ 900~+? 30~");
        let gaps = named(&seats, long);
        assert_eq!(cells(gaps), "? ? ? 50000000~+? ? 2060000000~");
        assert_eq!(num(gaps.get("unbucketed_tokens")), Some(100_000_000));
        let label = format!("live:{long}");
        assert_eq!(label.len(), 32);
        let cells = row(&table, &label);
        let (head, last) = cells.rsplit_once(' ').expect("cells");
        assert_eq!(head, "? ? ? 50.0M~+? ?");
        let science = last.strip_suffix('~').expect("approximate");
        assert!(science.contains('e') && science.len() <= 6, "{science}");
        assert!(table.contains("subagent"), "{table}");
        let _ = std::fs::remove_dir_all(root);
    }

    // Catches: predecessor read, resume clipped at launch, symlink followed, shared
    // transcript double counted, same owner twice, stores merged by UUID, failed
    // parent's child complete, retired dropped.
    #[test]
    fn owners_lineage_and_links_decide_what_is_read() {
        let root = world("hourly-owners");
        let files = [
            (CLAUDE_ID.to_owned(), "x 11:10:00Z 5 0 0 0"),
            (RETIRED_ID.to_owned(), "z 10:10:00Z 3 0 0 0"),
            (id(0xa0), "n 10:10:00Z 5 0 0 0"),
            (id(0xa1), "o 11:20:00Z 1000 0 0 0"),
            (id(0xa2), "y 09:10:00Z 6 0 0 0"),
            (id(0xa4), "l 10:10:00Z 2 0 0 0"),
        ];
        for (id, body) in files {
            write(&claude_file(&root, &id), &rows(body));
        }
        let outside = root.join("outside.jsonl");
        write(&outside, &rows("out 11:00:00Z 77 0 0 0"));
        std::os::unix::fs::symlink(&outside, claude_file(&root, &id(0xa3))).expect("symlink");
        let child = root.join(format!("claude/projects/work/{}/subagents", id(0xa3)));
        std::fs::create_dir_all(&child).expect("child");
        write(&child.join("agent-1.jsonl"), &rows("kid 11:00:00Z 9 0 0 0"));
        let other = root.join("claude2/projects/work");
        std::fs::create_dir_all(&other).expect("second store");
        let right = other.join(format!("{}.jsonl", id(0xa4)));
        write(&right, &rows("r 10:20:00Z 4 0 0 0"));
        let home = root.join("claude").display().to_string();
        let retire = |target: &str, id: &str, slot: &str| {
            format!(
                r#"{{"ts":"2026-09-08T10:00:00Z","actor":"lead","action":"retire","target":"{target}","ref":"{id}","target_slot":"{slot}","summary":"tool=claude profile=p config_home={home} config_home_base="}}"#
            ) + "\n"
        };
        let events = retire("shadow", CLAUDE_ID, "spawned.5")
            + &retire("past", RETIRED_ID, "spawned.6")
            + &retire("past", RETIRED_ID, "spawned.6");
        write(&root.join("sessions/live/events.jsonl"), &events);
        let roster = seat(&root, "main", "lead", "claude", CLAUDE_ID)
            + &seat(&root, "worker.0", "heir", "claude", &id(0xa0))
            + &format!("harness_session_prior.worker.0=claude:{}\n", id(0xa1))
            + "launch_time.worker.0=1788868800\n"
            + &seat(&root, "spawned.0", "solo", "claude", &id(0xa2))
            + &seat(&root, "spawned.1", "twin", "claude", &id(0xa2))
            + &seat(&root, "spawned.2", "linky", "claude", &id(0xa3))
            + &seat(&root, "spawned.3", "left", "claude", &id(0xa4))
            + &seat(&root, "spawned.4", "right", "claude", &id(0xa4))
                .replace("/claude\n", "/claude2\n");
        let (seats, table) = observe(&root, &roster);
        for name in ["lead", "solo", "twin", "shadow"] {
            assert_eq!(cells(named(&seats, name)), UNKNOWN, "{name}");
            let why = named(&seats, name).get_str("coverage_reason");
            assert!(why.is_some_and(|w| w.contains("conflict")), "{name}");
        }
        assert!(table.contains("conflict"), "{table}");
        let heir = named(&seats, "heir");
        assert_eq!(cells(heir), "0 0 0 5 0 0");
        assert_eq!(num(heir.get("predecessors_not_read")), Some(1));
        assert!(table.contains("predecessors not read (1)"), "{table}");
        let past = named(&seats, "past");
        assert_eq!(past.get("retired"), Some(&Value::Bool(true)));
        assert_eq!(cells(past), "0 0 0 3 0 0");
        let past = |seat: &&Value| seat.get_str("seat") == Some("past");
        assert_eq!(seats.iter().filter(past).count(), 1);
        assert_eq!(cells(named(&seats, "left")), "0 0 0 2 0 0");
        assert_eq!(cells(named(&seats, "right")), "0 0 0 4 0 0");
        let linky = cells(named(&seats, "linky"));
        assert!(linky.split(' ').all(|cell| cell.ends_with('?')), "{linky}");
        assert!(named(&seats, "linky").get_str("coverage_reason").is_some());
        assert_eq!(row(&table, "live:linky"), linky);
        let _ = std::fs::remove_dir_all(root);
    }

    // Catches: an unbounded call (all ten read), a seat-count cap (512 / 64 = 8
    // refuses the ninth) or a refusal not named per seat in slot order.
    #[test]
    fn the_512_mib_call_budget_names_every_seat_it_could_not_read() {
        let root = world("hourly-budget");
        let mut roster = String::new();
        for n in 0..10 {
            let path = claude_file(&root, &id(0xa0 + n));
            let hole = 60 * MIB * u64::from(n > 0);
            sparse(&path, "", hole, &rows("w 11:00:00Z 1 0 0 0"));
            let (slot, name) = (format!("spawned.{n}"), format!("s{n}"));
            roster += &seat(&root, &slot, &name, "claude", &id(0xa0 + n));
        }
        let (seats, table) = observe(&root, &roster);
        assert_eq!(seats.len(), 10);
        for (n, seat) in seats[..9].iter().enumerate() {
            assert_eq!(seat.get_str("slot"), Some(format!("spawned.{n}").as_str()));
            assert_eq!(seat.get("coverage_reason"), Some(&Value::Null), "{seat:?}");
            assert_eq!(num(list(seat.get("hours"))[4].get("known_tokens")), Some(1));
        }
        let why = seats[9].get_str("coverage_reason");
        assert_eq!(why, Some("not read (budget)"));
        assert_eq!(cells(&seats[9]), UNKNOWN);
        assert!(table.contains("not read (budget)"), "{table}");
        let _ = std::fs::remove_dir_all(root);
    }

    fn run(root: &Path, args: &[&str]) -> (Option<i32>, String) {
        let mut ae = crate::cli::ae();
        ae.env("HOME", root).env("AE_HOME", root);
        ae.env("CONFIG_FILE", root.join("config")).current_dir(root);
        let output = ae.args(args).output().expect("ae");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.code(), stdout)
    }

    // Catches: a broken flag grammar, the hourly path loading the price book, a
    // helper that drops or widens its one flag or reads the wall clock wrong,
    // stale help, changed default bytes, fuzz targets that miss the hourly parsers.
    #[test]
    fn hourly_surface_reads_no_price_book_and_leaves_default_output_unchanged() {
        let root = world("hourly-surface");
        let path = root.join("sessions/live");
        let dir = path.to_str().expect("session path");
        write(&root.join("config"), "[workspace]\nmain = lead\n");
        let meta =
            "schema=2\nsession=live\nseat.main=lead\nprofile.main=grok46\nagent_bin.main=grok\n";
        write(&path.join("meta"), meta);
        let (code, out) = run(&root, &["_usage", dir]);
        assert!(code == Some(0) && out == DEFAULT_HELPER, "{out}");
        let (code, json) = run(&root, &["usage", "--json"]);
        assert!(code == Some(0) && json.starts_with(r#"{"now":"#), "{json}");
        let fleet = json.split_once(',').map(|(_, rest)| rest.trim_end());
        assert_eq!(fleet, Some(DEFAULT_JSON), "{json}");
        let prices = "[workspace]\nmain = lead\n[prices]\na = same,1,2,3,4\nb = same,4,3,2,1\n";
        write(&root.join("config"), prices);
        assert_eq!(run(&root, &["usage"]).0, Some(2));
        assert_eq!(run(&root, &["_usage", dir, "--json"]).0, Some(2));
        let parsed = ae::usage::parse_args(&["--json", "--hourly", "live"].map(String::from));
        let parsed = parsed.expect("args");
        assert!(parsed.hourly && parsed.json && parsed.sessions == ["live"]);
        assert!(!ae::usage::parse_args(&[]).expect("bare").hourly);
        let twice = ae::usage::parse_args(&["--hourly", "--hourly"].map(String::from));
        assert_eq!(twice, Err("--hourly".to_owned()));
        let now = ae::time::Timestamp::now().epoch();
        let stamp = ae::time::Timestamp::from_epoch(now - 7200).to_string();
        let body = rows("k 11:10:00Z 5 0 0 0").replace("2026-09-08T11:10:00Z", &stamp);
        write(&claude_file(&root, CLAUDE_ID), &body);
        let counter = rows("09:00:00Z 40 0 0 40 0 0").replace("2026-09-08T09:00:00Z", &stamp);
        write(&codex_file(&root, CODEX_ID), &counter);
        let w = seat(&root, "worker.0", "w", "claude", CLAUDE_ID);
        let c = seat(&root, "spawned.0", "c", "codex", CODEX_ID);
        write(&path.join("meta"), &format!("{meta}{w}{c}"));
        assert_eq!(run(&root, &["usage", "--hourly"]).0, Some(0));
        let (code, table) = run(&root, &["@live", "usage", "--hourly"]);
        assert_eq!(code, Some(0), "{table}");
        assert_eq!(row(&table, "live:lead"), UNKNOWN);
        let either = ["0 0 0 5 0 0", "0 0 5 0 0 0"];
        assert!(either.contains(&row(&table, "live:w").as_str()), "{table}");
        let either = ["0~ 0~ 0~ 40~ 0~ 0~", "0~ 0~ 40~ 0~ 0~ 0~"];
        assert!(either.contains(&row(&table, "live:c").as_str()), "{table}");
        let twice = run(&root, &["_usage", dir, "--hourly", "--hourly"]);
        assert_eq!(twice.0, Some(2));
        let (code, help) = run(&root, &["@live", "usage", "--help"]);
        assert!(code == Some(0) && help.contains("--hourly"), "{help}");
        let (code, help) = run(&root, &["--help"]);
        assert!(code == Some(0) && help.contains("--hourly"), "{help}");
        let fuzz = format!("{}/fuzz/fuzz_targets", env!("CARGO_MANIFEST_DIR"));
        for target in ["usage_claude_transcript", "usage_codex_rollout"] {
            let source = std::fs::read_to_string(format!("{fuzz}/{target}.rs")).expect("fuzz");
            assert!(source.contains("usage::hourly::"), "{target}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// Money table, its JSON and the hourly table once `heir` moved off `left`, 9 USD, to
    /// `body`, whose first row costs 0.10 USD (25,000 opus input tokens). `calm` never moved.
    fn money(tool: &str, left: &str, body: &str) -> [String; 3] {
        let root = world(&format!("usd-{tool}-{}-{}", left.len(), body.len()));
        write(&claude_file(&root, RETIRED_ID), &rows("x - 900000 0 0 0"));
        let body = rows(body).replacen("fable-5-1", "opus-5-6", 1);
        write(&claude_file(&root, CLAUDE_ID), &body);
        let calm = seat(&root, "worker.0", "calm", "grok", CODEX_ID);
        let roster = calm + &seat(&root, "spawned.0", "heir", tool, CLAUDE_ID) + left;
        let (_, hourly) = observe(&root, &roster);
        let (name, path) = ("live".to_owned(), root.join("sessions/live"));
        let observed = ae::usage::observe(&ae::usage::Inputs {
            home: Some(&root),
            sessions: &[SessionInput { name, path }],
            prices: &ae::usage::prices::Book::default(),
            now: NOW,
        });
        let _ = std::fs::remove_dir_all(root);
        let [table, json] = [false, true].map(|json| ae::usage::render(&observed, json));
        [table, json, hourly]
    }

    // Catches: a total that reads complete after a move, old spend added, a gap unnamed,
    // miscounted, lost behind a seat without usage or laid on a neighbour, an error hidden.
    #[test]
    fn money_after_a_move_marks_every_total_and_names_the_gap_as_hourly_does() {
        let one = format!("harness_session_prior.spawned.0=claude:{RETIRED_ID}\n");
        let two = one.replace('=', &format!("=codex:{CODEX_ID},"));
        let [spent, idle] = ["a 11:10:00Z 25000 0 0 0", "user 11:10:00Z"];
        let twice = format!("{spent}\nb 11:20:00Z 10000 0 0 0");
        let told = [
            ("claude", &one, 1, spent, 1, "read", ""),
            ("claude", &two, 2, &*twice, 2, "read", ""),
            ("claude", &one, 1, idle, 0, "unreadable", "has no usage"),
            ("grok", &one, 1, spent, 0, "unsupported", ""),
        ]
        .map(|(tool, left, count, body, dimes, coverage, error)| {
            let [table, json, hourly] = money(tool, left, body);
            let gap = format!("predecessors not read ({count})");
            let line = format!("\nlive:heir: {gap}\n");
            assert!(hourly.contains(&line), "setup: {hourly}");
            let (usd, sum) = (format!(" 0.{dimes}0 (partial)"), dimes * 100_000);
            let (session, fleet) = table.split_once("\nfleet ").unwrap_or_default();
            let (calm, heir) = json.split_once("\"seat\":\"heir\"").unwrap_or_default();
            [
                session.contains(&usd),
                fleet.contains(&usd),
                table.contains(&line) && table.matches("predecessors").count() == 1,
                json.contains(&format!("\"total_usd_micro\":{sum},\"partial\":true")),
                json.contains(&format!("\"fleet_usd_micro\":{sum},\"fleet_partial\":true")),
                heir.split(",\"").any(|m| {
                    m.starts_with("coverage_reason") && m.contains(&gap) && m.contains(error)
                }),
                heir.contains(&format!("\"coverage\":\"{coverage}\"")) && table.contains(error),
                calm.contains("\"coverage_reason\":null"),
            ]
        });
        assert_eq!(told, [[true; 8]; 4]);
    }

    // Control, green before and after: no predecessor, so no mark and no name.
    #[test]
    fn money_of_a_seat_that_never_moved_stays_complete() {
        let said = money("claude", "", "a 11:10:00Z 25000 0 0 0");
        assert_eq!(said[0].matches(" 0.10  -\n").count(), 2, "{said:?}");
        assert!(said[1].contains("\"total_usd_micro\":100000,\"partial\":false"));
        assert!(said[1].contains("\"fleet_usd_micro\":100000,\"fleet_partial\":false"));
        assert!(!said.concat().contains("predecessors not read"));
    }
}

/// The complete set of exact model IDs priced before S2. The independent
/// coverage table in the S2 evidence records each prior rate and its snapshot
/// counterpart. New reviewed snapshots can change rates without losing coverage.
#[test]
fn catalog_keeps_all_previously_priced_exact_model_ids() {
    let legacy_ids = [
        "claude-fable-5-1",
        "claude-fable-5",
        "claude-opus-5",
        "claude-opus-4-8",
        "claude-sonnet-5",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-haiku-4-5",
        "claude-haiku-4-5-20251001",
        "gpt-5.6-sol",
        "gpt-5.6-luna",
        "gpt-5.6-terra",
        "gpt-6-astra",
        "gpt-6.1-sol",
        "gpt-6-luna",
        "gpt-6.2-sol",
        "gpt-6.2-astra",
    ];
    let missing: Vec<_> = legacy_ids
        .into_iter()
        .filter(|id| prices::lookup(id).is_none())
        .collect();
    assert!(
        missing.is_empty(),
        "legacy price coverage lost: {missing:?}"
    );
}

/// `models.dev/api.json`, 2026-11-28, official `openai` and `anthropic` rows.
/// Terra previously had no bundled rate. Opus's rates differ from marketplace
/// rows with the identical bare model ID. Astra has separate long-context rates.
#[test]
fn catalog_prices_use_native_vendor_base_rates() {
    let book = prices::Book::default();
    for (id, [input, cache_write, cache_read, output]) in [
        ("gpt-6.1-terra", [1_000_000, 1_250_000, 50_000, 5_000_000]),
        (
            "claude-opus-5-5",
            [4_000_000, 5_000_000, 200_000, 20_000_000],
        ),
        (
            "gpt-6-astra",
            [10_000_000, 12_500_000, 1_000_000, 50_000_000],
        ),
    ] {
        assert_eq!(
            book.price(id),
            Some(prices::Price {
                input,
                cache_write,
                cache_read,
                output
            }),
            "{id}",
        );
    }
}

#[test]
fn claude_56_native_rates_cover_input_five_minute_write_read_and_output() {
    let book = prices::Book::default();
    for (id, [input, cache_write, cache_read, output]) in [
        (
            "claude-opus-5-6",
            [4_000_000, 5_000_000, 200_000, 20_000_000],
        ),
        (
            "claude-sonnet-5-6",
            [2_000_000, 2_500_000, 100_000, 10_000_000],
        ),
    ] {
        assert_eq!(
            book.price(id),
            Some(prices::Price {
                input,
                cache_write,
                cache_read,
                output
            }),
            "{id}",
        );
    }
}

/// `models.dev/api.json`, 2026-11-28. The Zhipu AI row explicitly lists
/// zero cache-write cost. The `openai` row has no cache-write rate.
#[test]
fn a_zero_rate_can_be_priced() {
    assert_eq!(
        prices::Book::default().price("glm-5.3-flash"),
        Some(prices::Price {
            input: 119_520,
            cache_write: 0,
            cache_read: 34_360,
            output: 418_310,
        }),
    );
}

#[test]
fn a_native_row_with_a_missing_rate_stays_unpriced() {
    assert_eq!(prices::Book::default().price("gpt-4o"), None);
}

/// An exact human override is allowed for an ID that has no exact catalog row.
/// Calling the lookup for a neighbor may never supply that override or infer a
/// price merely because the string looks like a dated release of a known ID.
#[test]
fn catalog_rejects_unknown_dated_ids_and_exact_override_wins() {
    let model = "claude-opus-5-5";
    let unlisted = "claude-opus-5-5-20990101";
    let neighbor = "claude-opus-5-5-20990102";
    assert_eq!(prices::Book::default().price(unlisted), None);

    let root = super::cli::OwnedScratch::root("usage", "catalog-override");
    let config = root.path().join("config");
    std::fs::write(
        &config,
        format!("[prices]\nreal = {model},1,2,3,4\nunknown = {unlisted},5,6,7,8\n"),
    )
    .expect("price overrides");
    let book = prices::read(Some(&config), None).expect("valid exact overrides");
    for (id, [input, cache_write, cache_read, output]) in [
        (model, [1_000_000, 2_000_000, 3_000_000, 4_000_000]),
        (unlisted, [5_000_000, 6_000_000, 7_000_000, 8_000_000]),
    ] {
        assert_eq!(
            book.price(id),
            Some(prices::Price {
                input,
                cache_write,
                cache_read,
                output
            }),
            "{id}",
        );
    }
    assert_eq!(book.price(neighbor), None);
}

/// The dated Fable transcript ID is a named compatibility alias. A nearby
/// date is not a second alias. These are the native Fable 5.1 base rates.
#[test]
fn only_the_named_fable_release_alias_keeps_native_rates() {
    let book = prices::Book::default();
    assert_eq!(
        book.price("claude-fable-5-1-20260901"),
        Some(prices::Price {
            input: 10_000_000,
            cache_write: 12_500_000,
            cache_read: 250_000,
            output: 50_000_000,
        }),
    );
    assert_eq!(book.price("claude-fable-5-1-20260902"), None);
    assert_eq!(book.price("fable"), None);
}

#[test]
fn codex_priority_history_preserves_tokens_and_excludes_base_price() {
    let root = super::cli::OwnedScratch::root("usage", "cf-price");
    let store = root.join("codex");
    let day = store.join("sessions/2026/09/08");
    let session = root.join("sessions/live");
    std::fs::create_dir_all(&day).expect("Codex day");
    std::fs::create_dir_all(&session).expect("session");
    std::fs::write(
        session.join("meta"),
        format!(
            "schema=2\nseat.main=lead\nharness_session.main={CODEX_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            store.display()
        ),
    )
    .expect("meta");
    let sessions = [SessionInput {
        name: "live".to_owned(),
        path: session,
    }];
    let rollout = day.join(format!("rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"));
    for tier in ["default", "priority"] {
        // Both histories end on default with the same model and counter.
        // An earlier Fast turn still contributes to the cumulative count.
        std::fs::write(
            &rollout,
            format!(
                r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_settings":{{"service_tier":"{tier}"}}}}}}
{{"type":"turn_context","payload":{{"model":"gpt-5.6-sol"}}}}
{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":100,"output_tokens":10}}}}}}}}
{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_settings":{{"service_tier":"default"}}}}}}
{{"type":"turn_context","payload":{{"model":"gpt-5.6-sol"}}}}
{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":200,"output_tokens":20}}}}}}}}
"#
            ),
        )
        .expect("synthetic two-turn Codex rollout");
        let observation = ae::usage::observe(&Inputs {
            home: Some(&root),
            sessions: &sessions,
            prices: &prices::Book::default(),
            now: 1_788_858_600,
        });
        let result = &observation.sessions[0];
        let seat = &result.seats[0];
        assert_eq!((seat.tokens.input, seat.tokens.output), (200, 20));
        if tier == "priority" {
            assert_eq!(seat.usd_micro, None, "no base price on priority usage");
            assert_eq!(
                result.total.usd_micro, 0,
                "USD aggregate excludes the rollout"
            );
            assert!(
                result.total.partial,
                "tokens are present but spend is partial"
            );
            let rendered = ae::usage::render(&observation, false).to_ascii_lowercase();
            assert!(
                rendered.contains("priority") && rendered.contains("partial"),
                "{rendered}"
            );
            let json = ae::usage::render(&observation, true);
            assert!(
                json.contains("\"usd_micro\":null") && json.contains("\"partial\":true"),
                "{json}"
            );
        } else {
            assert!(seat.usd_micro.is_some_and(|cost| cost > 0));
            assert!(!result.total.partial);
        }
    }
}

/// Frozen regressions for the large-transcript and retired-journal usage scans.
mod usage_scan_spec {
    use super::{
        CLAUDE_ID, Coverage, Inputs, Observation, RETIRED_ID, SessionInput, Tokens, prices,
    };
    use std::fmt::Write as _;
    use std::io::{BufWriter, Seek, SeekFrom, Write as _};
    use std::path::{Path, PathBuf};

    const MIB: u64 = 1024 * 1024;
    const NOW: i64 = 1_788_858_600;
    const LEAD: &str = "schema=2\nsession=live\nseat.main=lead\nagent_bin.main=claude\n";

    fn scratch(tag: &str) -> super::super::cli::OwnedScratch {
        let scratch = super::super::cli::OwnedScratch::root("usage", tag);
        std::fs::create_dir_all(scratch.path().join("sessions/live")).expect("session directory");
        std::fs::create_dir_all(scratch.path().join(".claude/projects/work"))
            .expect("Claude project directory");
        scratch
    }

    fn transcript(root: &Path, id: &str) -> PathBuf {
        root.join(format!(".claude/projects/work/{id}.jsonl"))
    }

    fn assistant(id: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"req-{id}","message":{{"id":"{id}","model":"claude-fable-5-1","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#
        ) + "\n"
    }

    fn seat_meta(root: &Path, meta: &str) {
        std::fs::write(root.join("sessions/live/meta"), meta).expect("seat meta");
    }

    fn observe(root: &Path) -> Observation {
        ae::usage::observe(&Inputs {
            home: Some(root),
            sessions: &[SessionInput {
                name: "live".to_owned(),
                path: root.join("sessions/live"),
            }],
            prices: &prices::Book::default(),
            now: NOW,
        })
    }

    #[test]
    fn large_claude_seat_keeps_known_usage_on_both_sides_of_an_overlong_line() {
        let scratch = scratch("scan-large-claude");
        let root = scratch.path();
        seat_meta(root, &format!("{LEAD}harness_session.main={CLAUDE_ID}\n"));
        let path = transcript(root, CLAUDE_ID);
        let head = assistant("early", 7, 2) + &assistant("repeated", 1, 1);
        let tail = assistant("repeated", 11, 3) + &assistant("late", 5, 13);
        let expected = Tokens {
            input: 7 + 11 + 5,
            output: 2 + 3 + 13,
            ..Tokens::default()
        };

        std::fs::write(&path, format!("{head}{tail}")).expect("short transcript");
        let short = observe(root);
        let short = &short.sessions[0];
        assert_eq!(short.seats[0].coverage, Coverage::Read);
        assert_eq!(short.seats[0].tokens, expected);
        assert!(!short.total.partial);

        let mut file = std::fs::File::create(path).expect("sparse transcript");
        file.write_all(head.as_bytes()).expect("early usage");
        // The hole is one hostile line. The final newline releases the framer
        // to read actual usage beyond the former file cap.
        file.seek(SeekFrom::Start(513 * MIB)).expect("sparse hole");
        file.write_all(b"\n").expect("hole terminator");
        file.write_all(tail.as_bytes()).expect("late usage");
        drop(file);

        let large = observe(root);
        let session = &large.sessions[0];
        assert_eq!(session.seats[0].tokens, expected, "{session:?}");
        assert_eq!(session.total.tokens, expected);
        assert!(session.total.partial, "the middle line was skipped");

        let table = ae::usage::render(&large, false);
        let row: Vec<&str> = table
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .find(|cells| cells.starts_with(&["live", "lead", "claude"]))
            .unwrap_or_else(|| panic!("missing lead row:\n{table}"));
        // Accept an approximation marker without pinning its placement.
        assert_eq!(row[4].trim_matches('~'), "23", "{table}");
        assert_eq!(row[7].trim_matches('~'), "18", "{table}");
        assert!(
            table
                .lines()
                .any(|line| line.contains("lead") && line.contains("line")),
            "the table must explain the lead's partial coverage:\n{table}"
        );
    }

    #[test]
    fn large_journal_recovers_retirements_before_and_after_the_former_cutoff() {
        let scratch = scratch("scan-large-journal");
        let root = scratch.path();
        seat_meta(
            root,
            "schema=2\nsession=live\nseat.main=lead\nagent_bin.main=grok\n",
        );
        std::fs::write(transcript(root, CLAUDE_ID), assistant("early", 7, 2))
            .expect("early retired transcript");
        std::fs::write(transcript(root, RETIRED_ID), assistant("late", 11, 3))
            .expect("late retired transcript");
        let retire = |stamp: &str, name: &str, id: &str| {
            format!(
                r#"{{"ts":"2026-09-10T{stamp}Z","actor":"lead","action":"retire","target":"{name}","ref":"{id}","target_slot":"spawned.0","summary":"tool=claude profile=local config_home= config_home_base="}}"#
            )
        };
        let early = retire("09:00:00", "early", CLAUDE_ID);
        let late = retire("09:02:00", "late", RETIRED_ID);
        let journal = root.join("sessions/live/events.jsonl");
        let check = |observation: &Observation| {
            let session = &observation.sessions[0];
            assert!(!session.retired_scan_truncated, "{session:?}");
            assert!(session.retired_scan_failure.is_none(), "{session:?}");
            assert!(!session.total.partial, "{session:?}");
            assert_eq!(session.seats.iter().filter(|seat| seat.retired).count(), 2);
            for (name, input, output) in [("early (retired)", 7, 2), ("late (retired)", 11, 3)] {
                let seat = session
                    .seats
                    .iter()
                    .find(|seat| seat.retired && seat.seat == name)
                    .unwrap_or_else(|| panic!("missing {name}: {session:?}"));
                assert_eq!(seat.coverage, Coverage::Read);
                assert_eq!((seat.tokens.input, seat.tokens.output), (input, output));
            }
            assert_eq!(
                (session.total.tokens.input, session.total.tokens.output),
                (18, 5)
            );
        };

        std::fs::write(&journal, format!("{early}\n{late}\n")).expect("short journal");
        check(&observe(root));

        let mut file = BufWriter::new(std::fs::File::create(&journal).expect("wide journal"));
        writeln!(file, "{early}").expect("first retirement");
        let reason = "continue with the next item ".repeat(18);
        for _ in 0..10_000 {
            writeln!(
                file,
                r#"{{"ts":"2026-09-10T09:01:00Z","actor":"lead","actor_slot":"main","action":"state","ref":"working","summary":"{reason}"}}"#
            )
            .expect("journal filler");
        }
        // The same slot was reused between the two retirements.
        writeln!(file, "{late}").expect("second retirement");
        file.flush().expect("flush wide journal");
        assert!(std::fs::metadata(journal).expect("journal size").len() > 4 * MIB);

        check(&observe(root));
    }

    #[test]
    fn session_usage_names_each_unread_seat_with_its_actual_reason() {
        let scratch = scratch("scan-unread-reasons");
        let root = scratch.path();
        let mut meta = format!("{LEAD}harness_session.main={CLAUDE_ID}\n");
        let missing = ["ash", "birch", "cedar", "elm", "fir", "maple", "oak"];
        for (index, name) in missing.iter().enumerate() {
            let missing_id = format!("0199c0de-1234-4890-abcd-ef012345{index:04x}");
            writeln!(
                meta,
                "seat.spawned.{index}={name}\nagent_bin.spawned.{index}=claude\nharness_session.spawned.{index}={missing_id}"
            )
            .expect("missing seat meta");
        }
        meta.push_str("seat.worker.0=willow\nagent_bin.worker.0=claude\n");
        seat_meta(root, &meta);
        std::fs::write(transcript(root, CLAUDE_ID), assistant("valid", 7, 2))
            .expect("readable lead transcript");
        std::fs::write(root.join("config"), "[workspace]\nmain = lead\n").expect("config");

        let output = crate::cli::ae()
            .env("HOME", root)
            .env("AE_HOME", root)
            .env("CONFIG_FILE", root.join("config"))
            .current_dir(root)
            .args(["@live", "usage"])
            .output()
            .expect("session usage");
        assert!(output.status.success(), "{output:?}");
        let table = String::from_utf8_lossy(&output.stdout);
        let words = |line: &str, name: &str| {
            line.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .any(|word| word == name)
        };
        for name in missing {
            assert!(
                table
                    .lines()
                    .any(|line| words(line, name) && line.contains("transcript not found")),
                "the missing transcript reason must name {name}:\n{table}"
            );
        }
        assert!(
            table
                .lines()
                .any(|line| words(line, "willow") && line.contains("conversation id")),
            "the missing conversation id reason must name willow:\n{table}"
        );
    }
}

/// The driver's own pins around the frozen `usage_scan_spec`: the stream
/// ceiling, the table's partial cells and wrapped notes, legacy names, the
/// locate cap, an overlong journal row and the quota audit's unchanged cap.
mod usage_scan_driver {
    use super::{CLAUDE_ID, Coverage, Inputs, Observation, SessionInput, SessionUsage, prices};
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    const NOW: i64 = 1_788_858_600;
    const LEAD: &str = "schema=2\nsession=live\nseat.main=lead\nagent_bin.main=claude\n";
    const SUMMARY: &str = "tool=claude profile=local config_home= config_home_base=";

    fn scratch(tag: &str) -> super::super::cli::OwnedScratch {
        let scratch = super::super::cli::OwnedScratch::root("usage", tag);
        std::fs::create_dir_all(scratch.path().join("sessions/live")).expect("session directory");
        std::fs::create_dir_all(scratch.path().join(".claude/projects/work"))
            .expect("Claude project directory");
        scratch
    }

    fn transcript(root: &Path, id: &str) -> PathBuf {
        root.join(format!(".claude/projects/work/{id}.jsonl"))
    }

    fn observe(root: &Path) -> Observation {
        ae::usage::observe(&Inputs {
            home: Some(root),
            sessions: &[SessionInput {
                name: "live".to_owned(),
                path: root.join("sessions/live"),
            }],
            prices: &prices::Book::default(),
            now: NOW,
        })
    }

    fn retire(name: &str, id: Option<&str>, slot: &str, summary: bool) -> String {
        let id = id.map_or_else(String::new, |id| format!(r#","ref":"{id}""#));
        let summary = if summary {
            format!(r#","summary":"{SUMMARY}""#)
        } else {
            String::new()
        };
        format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"retire","target":"{name}"{id},"target_slot":"{slot}"{summary}}}"#
        ) + "\n"
    }

    fn birth_row(name: &str, slot: &str, n: u32) -> String {
        format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"worker-birth","target":"{name}","target_slot":"{slot}","birth_v":1,"birth":"0199c0de-1234-4890-abcd-ef01{n:08x}","birth_tool":"claude"}}"#
        ) + "\n"
    }

    fn retire_as(name: &str, id: &str, n: u32, tool: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"retire","target":"{name}","ref":"{id}","target_slot":"spawned.{n}","summary":"tool={tool} profile=local config_home= config_home_base="}}"#
        ) + "\n"
    }

    fn session(observed: &Observation) -> &SessionUsage {
        &observed.sessions[0]
    }

    #[test]
    fn a_transcript_past_the_stream_ceiling_is_named_with_its_exact_length() {
        let scratch = scratch("scan-ceiling");
        let root = scratch.path();
        std::fs::write(
            root.join("sessions/live/meta"),
            format!("{LEAD}harness_session.main={CLAUDE_ID}\n"),
        )
        .expect("meta");
        // Far over, and one byte over: the rounded sizes read equal in the
        // second case, so the reason names the bytes.
        for (size, rounded) in [(17 * GIB, "17 GiB"), (16 * GIB + 1, "16 GiB")] {
            std::fs::File::create(transcript(root, CLAUDE_ID))
                .expect("transcript")
                .set_len(size)
                .expect("sparse transcript");
            let observed = observe(root);
            let seat = &session(&observed).seats[0];
            let reason =
                format!("transcript {rounded} ({size} B) exceeds the 16 GiB stream ceiling");
            assert_eq!(seat.coverage, Coverage::Unreadable(reason.clone()));
            assert_eq!(seat.reason.as_deref(), Some(reason.as_str()));
            assert!(session(&observed).total.partial);
            let table = ae::usage::render(&observed, false);
            assert!(
                table.contains(&format!("live  unread ({reason}): lead")),
                "{table}"
            );
            let json = ae::usage::render(&observed, true);
            assert!(
                json.contains(&format!("\"coverage_reason\":\"{reason}\"")),
                "{json}"
            );
        }
    }

    #[test]
    fn a_partial_seat_shows_what_it_read_marked_approximate_and_says_why() {
        let scratch = scratch("scan-approximate");
        let root = scratch.path();
        std::fs::write(
            root.join("sessions/live/meta"),
            format!("{LEAD}harness_session.main={CLAUDE_ID}\n"),
        )
        .expect("meta");
        let mut body = String::from(
            r#"{"type":"assistant","requestId":"r1","message":{"id":"m1","model":"claude-fable-5-1","usage":{"input_tokens":5,"output_tokens":3}}}"#,
        );
        body.push('\n');
        body.push_str(&"x".repeat(1024 * 1024 + 1));
        body.push('\n');
        std::fs::write(transcript(root, CLAUDE_ID), body).expect("transcript");
        let observed = observe(root);
        let seat = &session(&observed).seats[0];
        assert_eq!(seat.coverage, Coverage::Truncated);
        assert_eq!(
            seat.reason.as_deref(),
            Some("1 line over the 1 MiB line cap was skipped")
        );
        let table = ae::usage::render(&observed, false);
        let row = table
            .lines()
            .find(|line| line.contains("lead") && line.contains("claude"))
            .expect("lead row");
        assert!(row.contains("5~") && row.contains("3~"), "{row}");
        assert!(
            table.contains("live  partial (1 line over the 1 MiB line cap was skipped): lead"),
            "{table}"
        );
    }

    #[test]
    fn unread_seats_are_all_named_and_the_note_wraps_with_its_prefix() {
        let scratch = scratch("scan-wrap");
        let root = scratch.path();
        let mut meta = LEAD.to_owned();
        let names: Vec<String> = (0..40).map(|n| format!("worker-number-{n}")).collect();
        for (index, name) in names.iter().enumerate() {
            let id = format!("0199c0de-1234-4890-abcd-ef01234{index:05x}");
            writeln!(
                meta,
                "seat.spawned.{index}={name}\nagent_bin.spawned.{index}=claude\nharness_session.spawned.{index}={id}"
            )
            .expect("meta row");
        }
        std::fs::write(root.join("sessions/live/meta"), meta).expect("meta");
        let table = ae::usage::render(&observe(root), false);
        let prefix = "live  unread (transcript not found): ";
        let notes: Vec<&str> = table
            .lines()
            .filter(|line| line.starts_with(prefix))
            .collect();
        assert!(notes.len() > 1, "{table}");
        assert!(
            notes.len() < names.len(),
            "the names share notes, not one note each:\n{table}"
        );
        for line in &notes {
            assert!(line.chars().count() <= 100, "{line}");
        }
        // Every name exactly once: comma-delimited, so worker-number-1 is not
        // satisfied by worker-number-10.
        let mut listed: Vec<&str> = notes
            .iter()
            .filter_map(|line| line.strip_prefix(prefix))
            .flat_map(|rest| rest.split(", "))
            .collect();
        listed.sort_unstable();
        let mut expected: Vec<&str> = names.iter().map(String::as_str).collect();
        expected.sort_unstable();
        assert_eq!(listed, expected, "{table}");
    }

    #[test]
    fn legacy_retire_rows_keep_their_pinned_line_and_name_each_seat() {
        let scratch = scratch("scan-legacy");
        let root = scratch.path();
        std::fs::write(root.join("sessions/live/meta"), LEAD).expect("meta");
        let mut journal = String::new();
        for name in ["old-one", "old-two"] {
            writeln!(
                journal,
                r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"retire","target":"{name}"}}"#
            )
            .expect("legacy row");
        }
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        assert_eq!(session(&observed).legacy_retired_unlocated, 2);
        assert_eq!(
            session(&observed).legacy_retired_names,
            ["old-one", "old-two"]
        );
        let table = ae::usage::render(&observed, false);
        assert!(
            table.contains("live  retired: 2 seats unlocated (legacy retire events)"),
            "{table}"
        );
        assert!(
            table.contains("live  legacy retire events name: old-one, old-two"),
            "{table}"
        );
        assert!(
            ae::usage::render(&observed, true)
                .contains("\"legacy_retired_names\":[\"old-one\",\"old-two\"]")
        );
    }

    #[test]
    fn retired_seats_past_the_locate_cap_are_named_rows_not_silence() {
        let scratch = scratch("scan-locate-cap");
        let root = scratch.path();
        std::fs::write(root.join("sessions/live/meta"), LEAD).expect("meta");
        let mut journal = String::new();
        // More rows than any row cap a scan could hold: every one stays named.
        let rows = 70_000_u32;
        for n in 0..rows {
            let id = format!("0199c0de-1234-4890-abcd-ef01{n:08x}");
            journal.push_str(&retire(
                &format!("gone-{n}"),
                Some(&id),
                &format!("spawned.{n}"),
                true,
            ));
        }
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let seats = &session(&observed).seats;
        let capped: Vec<&str> = seats
            .iter()
            .filter(|seat| seat.coverage == Coverage::Truncated)
            .map(|seat| seat.seat.as_str())
            .collect();
        // The inventory is the retirements: the lead's own current row is not one.
        assert_eq!(seats.iter().filter(|seat| seat.retired).count(), 70_000);
        assert_eq!(capped.len(), 70_000 - 2048);
        assert_eq!(capped.first().copied(), Some("gone-2048 (retired)"));
        assert_eq!(capped.last().copied(), Some("gone-69999 (retired)"));
        assert!(
            seats
                .iter()
                .filter(|seat| seat.retired)
                .all(|seat| seat.reason.is_some() || seat.coverage == Coverage::Read)
        );
        assert!(session(&observed).total.partial);
        let table = ae::usage::render(&observed, false);
        assert!(
            table.contains("not read: more than 2048 retired seats in one journal"),
            "{table}"
        );
    }

    #[test]
    fn an_overlong_journal_row_is_counted_and_later_rows_still_count() {
        let scratch = scratch("scan-overlong-row");
        let root = scratch.path();
        std::fs::write(root.join("sessions/live/meta"), LEAD).expect("meta");
        let mut journal = format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"state","summary":"{}"}}"#,
            "y".repeat(70 * 1024)
        );
        journal.push('\n');
        journal.push_str(&retire("after", Some(super::RETIRED_ID), "spawned.0", true));
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        assert_eq!(
            session(&observed).retired_scan_failure.as_deref(),
            Some("1 journal row over the 64 KiB row cap was skipped")
        );
        assert!(
            session(&observed)
                .seats
                .iter()
                .any(|seat| seat.seat.starts_with("after"))
        );
        assert!(session(&observed).total.partial);
    }

    /// `ae quota --profiles` over one planted Claude seat, as the pure seam
    /// renders it with a 4 GiB transcript budget.
    fn audit_view(root: &Path, id: &str) -> String {
        std::fs::create_dir_all(root.join(".ae/sessions/audit")).expect("sessions");
        std::fs::write(
            root.join("config"),
            "[clients]\nclaude = claude\n[profiles]\np = claude --model fable\n",
        )
        .expect("config");
        std::fs::write(
            root.join(".ae/sessions/audit/meta"),
            format!(
                "schema=2\nmode=local\nseat.main=s-main\nprofile.main=p\nagent_bin.main=claude\nharness_session.main={id}\nconfig_home.main={}\nlaunch_time.main={NOW}\n",
                root.join(".claude").display()
            ),
        )
        .expect("meta");
        let (config, sessions) = (root.join("config"), root.join(".ae/sessions"));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = ae::quota::run_profiles(
            &ae::quota::Inputs {
                home: Some(root),
                global: Some(&config),
                local: None,
                sessions: Some(&sessions),
                now: NOW,
            },
            4 * GIB,
            &mut out,
            &mut err,
        )
        .expect("the view renders");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn the_quota_audit_keeps_its_seat_cap_and_names_the_seat_it_skipped() {
        let scratch = scratch("scan-audit-cap");
        let root = scratch.path();
        let id = "01a08046-1974-7000-8000-000000000001";
        std::fs::File::create(transcript(root, id))
            .expect("transcript")
            .set_len(600 * MIB)
            .expect("sparse transcript");
        let text = audit_view(root, id);
        assert!(
            text.contains("not read (budget or seat cap)"),
            "the audit reads a seat whole or names it:\n{text}"
        );
    }

    /// The seat cap is a limit, not a refusal point: a seat of exactly 512 MiB
    /// is read, and one byte more is named as skipped. Both are sparse files of
    /// literal lengths, never derived from the constant under test.
    #[test]
    fn the_quota_audit_reads_a_seat_of_exactly_the_cap_and_names_one_byte_more() {
        let scratch = scratch("scan-audit-cap-edge");
        let root = scratch.path();
        let id = "01a08046-1974-7000-8000-000000000003";
        let refusal = "not read (budget or seat cap)";
        // One known record, then a sparse tail up to the literal length.
        std::fs::write(
            transcript(root, id),
            concat!(
                r#"{"type":"assistant","message":{"id":"m1","model":"claude-fable-5-1","usage":{"output_tokens":7}}}"#,
                "\n"
            ),
        )
        .expect("transcript");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(transcript(root, id))
            .expect("transcript");
        file.set_len(536_870_912).expect("sparse transcript");
        drop(file);
        let at_cap = audit_view(root, id);
        assert!(
            at_cap.contains("output=7") && !at_cap.contains(refusal),
            "a seat at the cap is read and its known usage reported:\n{at_cap}"
        );
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(transcript(root, id))
            .expect("transcript");
        file.set_len(536_870_913).expect("sparse transcript");
        drop(file);
        let over = audit_view(root, id);
        assert!(
            over.contains(refusal),
            "one byte over the cap is named:\n{over}"
        );
    }

    /// The observer's retained-memory allowance is the observer's: a transcript
    /// the audit's own byte budget admits loses nothing to it. 17,000 records
    /// under distinct 8 KiB message ids retain about 140 MB by the observer's
    /// count, past its 128 MiB allowance, in a 140 MB file well under the
    /// audit's 512 MiB seat cap.
    #[test]
    fn the_quota_audit_reads_a_seat_within_its_budget_whole_whatever_the_observer_allowance() {
        use std::io::Write as _;
        let scratch = scratch("scan-audit-whole");
        let root = scratch.path();
        let id = "01a08046-1974-7000-8000-000000000002";
        let records = 17_000_u32;
        let mut file = std::io::BufWriter::new(
            std::fs::File::create(transcript(root, id)).expect("transcript"),
        );
        let pad = "x".repeat(8 * 1024);
        for n in 0..records {
            writeln!(
                file,
                r#"{{"type":"assistant","message":{{"id":"m{n}-{pad}","model":"claude-fable-5-1","usage":{{"output_tokens":1}}}}}}"#
            )
            .expect("record");
        }
        file.flush().expect("flush");
        drop(file);
        let text = audit_view(root, id);
        assert!(
            text.contains(&format!("output={records}")),
            "the audit lost records to the observer's allowance:\n{text}"
        );
        assert!(!text.contains("not read"), "{text}");
    }

    #[test]
    fn tools_without_a_transcript_source_never_spend_the_locate_allowance() {
        let scratch = scratch("scan-unsupported-locate");
        let root = scratch.path();
        std::fs::write(root.join("sessions/live/meta"), LEAD).expect("meta");
        let mut journal = String::new();
        let id = |n: u32| format!("0199c0de-1234-4890-abcd-ef01{n:08x}");
        // More unsupported retirements than the allowance, then claude ones.
        for n in 0..2100_u32 {
            journal.push_str(&retire_as(&format!("oc{n}"), &id(n), n, "opencode"));
        }
        for n in 2100..2103_u32 {
            journal.push_str(&retire_as(&format!("cl{n}"), &id(n), n, "claude"));
        }
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let seats = &session(&observed).seats;
        assert_eq!(seats.iter().filter(|seat| seat.retired).count(), 2103);
        assert!(
            !seats
                .iter()
                .any(|seat| seat.coverage == Coverage::Truncated),
            "no row may be capped: nothing was located"
        );
        let unsupported = seats
            .iter()
            .filter(|seat| seat.coverage == Coverage::Unsupported)
            .count();
        assert_eq!(unsupported, 2100);
        let missing = seats
            .iter()
            .filter(|seat| {
                seat.seat.starts_with("cl")
                    && seat.coverage == Coverage::Unreadable("transcript not found".to_owned())
            })
            .count();
        assert_eq!(missing, 3, "the claude rows were located and not found");
    }

    /// One live seat that spent tokens on two models has two usage rows. It
    /// is still one seat: the earlier certificate of the reborn slot stays named.
    #[test]
    fn a_live_seat_with_two_usage_rows_accounts_for_one_certificate() {
        let scratch = scratch("scan-births-rows");
        let root = scratch.path();
        let id = "0199c0de-1234-4890-abcd-ef0200000000";
        let meta = format!(
            "{LEAD}seat.spawned.0=dual\nagent_bin.spawned.0=claude\nharness_session.spawned.0={id}\n"
        );
        std::fs::write(root.join("sessions/live/meta"), meta).expect("meta");
        let records = [
            r#"{"type":"assistant","requestId":"r1","message":{"id":"m1","model":"claude-fable-5-1","usage":{"input_tokens":5,"output_tokens":3}}}"#,
            r#"{"type":"assistant","requestId":"r2","message":{"id":"m2","model":"claude-sonnet-5-5","usage":{"input_tokens":7,"output_tokens":2}}}"#,
        ];
        std::fs::write(transcript(root, id), records.join("\n") + "\n").expect("transcript");
        let mut journal = String::new();
        journal.push_str(&birth_row("dual", "spawned.0", 1));
        journal.push_str(&birth_row("dual", "spawned.0", 2));
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let live = session(&observed);
        assert_eq!(
            live.seats.iter().filter(|seat| seat.seat == "dual").count(),
            2,
            "the seat has one row per model"
        );
        assert_eq!(live.unmatched_births, ["dual"]);
    }

    #[test]
    fn a_certified_worker_with_no_retire_row_is_named_and_makes_the_total_partial() {
        let scratch = scratch("scan-births");
        let root = scratch.path();
        let id = |n: u32| format!("0199c0de-1234-4890-abcd-ef02{n:08x}");
        let meta = format!(
            "{LEAD}seat.spawned.0=still-here\nagent_bin.spawned.0=claude\nharness_session.spawned.0={}\n",
            id(0)
        );
        std::fs::write(root.join("sessions/live/meta"), meta).expect("meta");
        let mut journal = String::new();
        journal.push_str(&birth_row("still-here", "spawned.0", 0));
        journal.push_str(&birth_row("gone-one", "spawned.1", 1));
        journal.push_str(&retire_as("gone-one", &id(1), 1, "claude"));
        journal.push_str(&birth_row("lost-one", "spawned.2", 2));
        journal.push_str(&birth_row("lost-two", "spawned.3", 3));
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let live = session(&observed);
        assert_eq!(live.unmatched_births, ["lost-one", "lost-two"]);
        assert!(live.total.partial);
        assert!(
            live.seats
                .iter()
                .any(|seat| seat.seat == "gone-one (retired)"),
            "a retired seat with a row is still a seat"
        );
        let table = ae::usage::render(&observed, false);
        assert!(
            table
                .contains("live  retired: no retire row for 2 worker births: lost-one, lost-two\n"),
            "{table}"
        );
        assert!(!table.contains("full list"), "{table}");
        let json = ae::usage::render(&observed, true);
        assert!(
            json.contains("\"unmatched_births\":[\"lost-one\",\"lost-two\"]"),
            "{json}"
        );
    }

    /// The table names three unretired workers and counts the rest; only the
    /// JSON carries the fourth and fifth.
    #[test]
    fn many_unretired_workers_are_counted_in_the_table_and_listed_in_the_json() {
        let scratch = scratch("scan-births-many");
        let root = scratch.path();
        let id = "0199c0de-1234-4890-abcd-ef0200000000";
        let meta = format!(
            "{LEAD}seat.spawned.0=still-here\nagent_bin.spawned.0=claude\nharness_session.spawned.0={id}\n"
        );
        std::fs::write(root.join("sessions/live/meta"), meta).expect("meta");
        let mut journal = String::new();
        journal.push_str(&birth_row("still-here", "spawned.0", 0));
        let lost = [
            "lost-one",
            "lost-two",
            "lost-three",
            "lost-four",
            "lost-five",
        ];
        for (n, name) in (1_u32..).zip(lost) {
            journal.push_str(&birth_row(name, &format!("spawned.{n}"), n));
        }
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let live = session(&observed);
        assert_eq!(live.unmatched_births.len(), 5);
        assert!(live.total.partial);
        let table = ae::usage::render(&observed, false);
        assert!(
            table.contains(
                "live  retired: no retire row for 5 worker births: lost-one, lost-two, lost-three, +2 more; full list: --json\n"
            ),
            "{table}"
        );
        assert!(!table.contains("lost-four"), "{table}");
        assert!(!table.contains("lost-five"), "{table}");
        let json = ae::usage::render(&observed, true);
        assert!(
            json.contains(
                "\"unmatched_births\":[\"lost-one\",\"lost-two\",\"lost-three\",\"lost-four\",\"lost-five\"]"
            ),
            "{json}"
        );
    }

    /// With the roster unreadable no worker can be called retired: the meta
    /// failure is the one note, and no certificate is listed as a gap.
    #[test]
    fn births_are_not_judged_when_the_roster_cannot_be_read() {
        let scratch = scratch("scan-births-no-roster");
        let root = scratch.path();
        std::fs::remove_dir_all(root.join("sessions/live")).expect("fresh session directory");
        std::fs::create_dir_all(root.join("sessions/live/meta")).expect("invalid meta directory");
        let mut journal = String::new();
        journal.push_str(&birth_row("unknown-one", "spawned.1", 1));
        journal.push_str(&birth_row("unknown-two", "spawned.2", 2));
        std::fs::write(root.join("sessions/live/events.jsonl"), journal).expect("journal");
        let observed = observe(root);
        let live = session(&observed);
        assert!(live.meta_scan_failure.is_some());
        assert!(
            live.unmatched_births.is_empty(),
            "{:?}",
            live.unmatched_births
        );
        assert!(live.total.partial);
        let table = ae::usage::render(&observed, false);
        assert!(!table.contains("worker births"), "{table}");
        assert!(
            table.contains("live  seats: unread (session meta scan failed:"),
            "{table}"
        );
    }
}

/// Cache writes at the price of their duration, and the line about headless
/// fleet jobs. The rates are those of the Anthropic price page (30 December
/// 2026): a five-minute write costs 1.25 times the input price, a one-hour
/// write 2 times. Sonnet 5.6, USD per million: input 2, five-minute write
/// 2.50, one-hour write 4, read 0.10, output 10.
mod cache_writes {
    use super::{CLAUDE_ID, CODEX_ID, Inputs, Observation, RETIRED_ID, SessionInput, prices};
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

    const SONNET: &str = "claude-sonnet-5-6";
    const NOW: i64 = 1_788_858_600;
    const NOTE: &str = "ae fleet run jobs are not counted here.";

    fn scratch(tag: &str) -> super::super::cli::OwnedScratch {
        let scratch = super::super::cli::OwnedScratch::root("usage", tag);
        for dir in ["sessions/live", ".claude/projects/work"] {
            std::fs::create_dir_all(scratch.path().join(dir)).expect("store");
        }
        scratch
    }

    /// One request; `writes` is the text of its cache-write fields, as recorded.
    fn request(id: &str, model: &str, [input, read, output]: [u64; 3], writes: &str) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"req-{id}","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},{writes}"cache_read_input_tokens":{read},"output_tokens":{output}}}}}}}"#
        ) + "\n"
    }

    /// The fields that Claude Code writes today: the sum and both of its parts.
    fn parts(sum: &str, five: &str, hour: &str) -> String {
        format!(
            r#""cache_creation_input_tokens":{sum},"cache_creation":{{"ephemeral_5m_input_tokens":{five},"ephemeral_1h_input_tokens":{hour}}},"#
        )
    }

    fn split(five: u64, hour: u64) -> String {
        parts(
            &(five + hour).to_string(),
            &five.to_string(),
            &hour.to_string(),
        )
    }

    /// The field of an old row: the sum alone.
    fn sum_only(sum: u64) -> String {
        format!(r#""cache_creation_input_tokens":{sum},"#)
    }

    fn transcript(root: &Path, id: &str) -> PathBuf {
        root.join(format!(".claude/projects/work/{id}.jsonl"))
    }

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, body).expect("fixture");
    }

    /// Observe `seats`, each a name with the body of its transcript.
    fn observe(root: &Path, seats: &[(&str, String)], book: &prices::Book) -> Observation {
        let mut meta = "schema=2\nsession=live\n".to_owned();
        for (n, (name, body)) in seats.iter().enumerate() {
            let slot = if n == 0 {
                "main".to_owned()
            } else {
                format!("worker.{}", n - 1)
            };
            let id = format!("0199c0de-1234-4890-abcd-ef01234567{n:02x}");
            write(&transcript(root, &id), body);
            let _ = writeln!(
                meta,
                "seat.{slot}={name}\nagent_bin.{slot}=claude\nharness_session.{slot}={id}"
            );
        }
        write(&root.join("sessions/live/meta"), &meta);
        look(root, book)
    }

    fn look(root: &Path, book: &prices::Book) -> Observation {
        ae::usage::observe(&Inputs {
            home: Some(root),
            sessions: &[SessionInput {
                name: "live".to_owned(),
                path: root.join("sessions/live"),
            }],
            prices: book,
            now: NOW,
        })
    }

    /// The model cell and the cost cell of the row that starts with `head`.
    fn cells(table: &str, head: &[&str]) -> (String, String) {
        let row: Vec<&str> = table
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .find(|cells| cells.starts_with(head))
            .unwrap_or_else(|| panic!("no row {head:?}:\n{table}"));
        (row[3].to_owned(), row[8].to_owned())
    }

    // The four measured seats of 30 December 2026: the client's own status line
    // said 0.28, 0.19, 0.15 and 0.15 USD.
    // Catches: one-hour writes at the five-minute price, a total, a JSON field
    // or a table cell that disagrees with its rows, a mark on an exact row.
    #[test]
    fn one_hour_writes_cost_what_the_client_says() {
        let scratch = scratch("hour-oracle");
        let seats = [
            ("flead", [34, 655_221, 4_743], 42_176),
            ("ann", [10, 214_412, 1_267], 38_319),
            ("cat", [10, 190_769, 1_026], 30_499),
            ("glead", [4, 63_580, 276], 34_294),
        ]
        .map(|(name, tokens, hour)| (name, request(name, SONNET, tokens, &split(0, hour))));
        let seen = observe(scratch.path(), &seats, &prices::Book::default());
        let session = &seen.sessions[0];
        let micro: Vec<_> = session.seats.iter().map(|seat| seat.usd_micro).collect();
        assert_eq!(
            micro,
            [Some(281_724), Some(187_407), Some(151_353), Some(146_302)]
        );
        assert_eq!(session.total.usd_micro, 766_786);
        assert_eq!(session.total.tokens.cache_write, 145_288);
        let table = ae::usage::render(&seen, false);
        for (name, usd) in [
            ("flead", "0.28"),
            ("ann", "0.19"),
            ("cat", "0.15"),
            ("glead", "0.15"),
        ] {
            assert_eq!(
                cells(&table, &["live", name]),
                (SONNET.to_owned(), usd.to_owned()),
                "{table}"
            );
        }
        assert_eq!(cells(&table, &["live", "total"]).1, "0.77", "{table}");
        assert_eq!(cells(&table, &["fleet", "total"]).1, "0.77", "{table}");
        let json = ae::usage::render(&seen, true);
        for field in [
            r#""cache_write_tokens":42176,"cache_read_tokens":655221,"output_tokens":4743,"usd_micro":281724"#,
            r#""total_cache_write_tokens":145288"#,
            r#""total_usd_micro":766786,"partial":false"#,
            r#""fleet_cache_write_tokens":145288"#,
            r#""fleet_usd_micro":766786,"fleet_partial":false"#,
        ] {
            assert!(json.contains(field), "{field} in {json}");
        }
        assert!(!json.contains(r#""approximate":true"#), "{json}");
    }

    // Catches: the parts added to the sum, one duration for the whole row, a
    // changed five-minute price, a row without writes that becomes an estimate.
    #[test]
    fn each_duration_has_its_own_price_and_the_sum_counts_once() {
        let scratch = scratch("hour-mixed");
        let none = [0, 0, 0];
        let seats = [
            ("both", request("a", SONNET, none, &split(1_000, 2_000))),
            ("five", request("b", SONNET, none, &split(3_000, 0))),
            ("zero", request("c", SONNET, [100, 0, 0], &sum_only(0))),
            ("bare", request("d", SONNET, [100, 0, 0], "")),
        ];
        let seen = observe(scratch.path(), &seats, &prices::Book::default());
        let rows: Vec<_> = seen.sessions[0]
            .seats
            .iter()
            .map(|seat| (seat.tokens.cache_write, seat.usd_micro, seat.approximate))
            .collect();
        assert_eq!(
            rows,
            [
                (3_000, Some(2_500 + 8_000), false),
                (3_000, Some(7_500), false),
                (0, Some(200), false),
                (0, Some(200), false),
            ]
        );
    }

    // Catches: an old row whose price changes, an estimate that looks exact, a
    // mark on its neighbour, a total called partial although every token counts.
    #[test]
    fn a_row_with_only_the_sum_keeps_its_price_and_is_marked() {
        let scratch = scratch("hour-old");
        let seats = [
            ("old", request("a", SONNET, [0, 0, 0], &sum_only(40_000))),
            ("new", request("b", SONNET, [0, 0, 0], &split(40_000, 0))),
        ];
        let seen = observe(scratch.path(), &seats, &prices::Book::default());
        let rows: Vec<_> = seen.sessions[0]
            .seats
            .iter()
            .map(|seat| (seat.usd_micro, seat.approximate))
            .collect();
        assert_eq!(rows, [(Some(100_000), true), (Some(100_000), false)]);
        assert!(!seen.sessions[0].total.partial);
        let table = ae::usage::render(&seen, false);
        assert_eq!(cells(&table, &["live", "old"]).0, format!("~{SONNET}"));
        assert_eq!(cells(&table, &["live", "new"]).0, SONNET);
        assert!(!table.contains("(partial)"), "{table}");
    }

    // Catches: parts trusted over the sum, more one-hour tokens than writes, a
    // damaged part that passes as exact, a check that overflows.
    #[test]
    fn parts_that_do_not_give_the_sum_are_an_estimate() {
        let scratch = scratch("hour-damaged");
        let largest = u64::MAX.to_string();
        let max = largest.as_str();
        // Sum, five-minute part, one-hour part; tokens and price that count.
        let cases = [
            ("5000", "1000", "2000", 5_000, Some(7_500 + 8_000)),
            ("5000", "4000", "9000", 5_000, Some(20_000)),
            ("5000", "\"x\"", "2000", 5_000, Some(7_500 + 8_000)),
            ("5000", "5000", "-1", 5_000, Some(12_500)),
            ("5000", "null", "null", 5_000, Some(12_500)),
            ("0", max, "1", 0, Some(0)),
            (max, max, "1", u64::MAX, None),
        ];
        let whole = 3;
        let names = ["s0", "s1", "s2", "s3", "s4", "s5", "s6"];
        let seats: Vec<_> = names
            .into_iter()
            .zip(cases)
            .map(|(name, (sum, five, hour, ..))| {
                let body = request("a", SONNET, [0, 0, 0], &parts(sum, five, hour));
                (name, body)
            })
            .collect();
        let seen = observe(scratch.path(), &seats, &prices::Book::default());
        assert_eq!(seen.sessions[0].seats.len(), cases.len(), "SETUP");
        for (n, (seat, case)) in seen.sessions[0].seats.iter().zip(cases).enumerate() {
            let (.., tokens, price) = case;
            let told = (seat.tokens.cache_write, seat.usd_micro);
            assert_eq!(told, (tokens, price), "case {n}: {case:?}");
            // A part that cannot be read counts 0. In this one case the other
            // part gives the whole sum, so nothing is open.
            assert_eq!(seat.approximate, n != whole, "case {n}: {case:?}");
        }
    }

    // Catches: a one-hour price taken from the write rate or from the bundled
    // book when the config names its own input price.
    #[test]
    fn an_override_prices_one_hour_writes_from_its_own_input_rate() {
        let scratch = scratch("hour-override");
        let config = scratch.path().join("prices.ini");
        write(&config, "[prices]\nmine = claude-sonnet-5-6,3,9,0,0\n");
        let book = prices::read(Some(&config), None).expect("override");
        let body = request("a", SONNET, [0, 0, 0], &split(1_000, 1_000));
        let seen = observe(scratch.path(), &[("lead", body)], &book);
        assert_eq!(seen.sessions[0].seats[0].usd_micro, Some(9_000 + 6_000));
    }

    // Catches: a split that stays with a replaced snapshot, a replayed parent
    // request counted again, a sidechain or a second request that loses its
    // split or its mark.
    #[test]
    fn the_split_follows_the_request_that_counts() {
        let scratch = scratch("hour-merge");
        let root = scratch.path();
        let grown = request("a", SONNET, [0, 0, 1], &split(1_000, 0))
            + &request("a", SONNET, [0, 0, 2], &split(0, 2_000));
        let opus = "claude-opus-5-6";
        let old = request("b", opus, [0, 0, 0], &split(0, 1_000))
            + &request("c", opus, [0, 0, 0], &sum_only(1_000));
        let id = "0199c0de-1234-4890-abcd-ef0123456700";
        let side = request("a", SONNET, [0, 0, 9], &split(0, 9_000))
            + &request("d", SONNET, [0, 0, 0], &split(0, 500));
        write(
            &root.join(format!(
                ".claude/projects/work/{id}/subagents/agent-one.jsonl"
            )),
            &side,
        );
        let seen = observe(root, &[("lead", grown + &old)], &prices::Book::default());
        let rows: Vec<_> = seen.sessions[0]
            .seats
            .iter()
            .map(|seat| {
                let writes = seat.tokens.cache_write;
                (&*seat.model, writes, seat.usd_micro, seat.approximate)
            })
            .collect();
        assert_eq!(
            rows,
            [
                (SONNET, 2_500, Some(20 + 8_000 + 2_000), false),
                (opus, 2_000, Some(8_000 + 5_000), true),
            ]
        );
    }

    // Catches: a second price path for the seats that left the session.
    #[test]
    fn a_retired_seat_pays_the_same_price() {
        let scratch = scratch("hour-retired");
        let root = scratch.path();
        let body = request("a", SONNET, [0, 0, 0], &split(0, 50_000));
        write(&transcript(root, RETIRED_ID), &body);
        let home = root.join(".claude");
        let event = format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"retire","target":"past","ref":"{RETIRED_ID}","target_slot":"spawned.1","summary":"tool=claude profile=son config_home={} config_home_base="}}"#,
            home.display()
        );
        write(&root.join("sessions/live/events.jsonl"), &(event + "\n"));
        let seen = observe(root, &[("lead", body)], &prices::Book::default());
        let rows: Vec<_> = seen.sessions[0]
            .seats
            .iter()
            .map(|seat| (&*seat.seat, seat.usd_micro, seat.approximate))
            .collect();
        let price = Some(200_000);
        assert_eq!(
            rows,
            [("lead", price, false), ("past (retired)", price, false)]
        );
        assert_eq!(seen.sessions[0].total.usd_micro, 400_000);
    }

    // Control, green before and after: a Codex row knows no duration, and that
    // makes no estimate of it.
    #[test]
    fn codex_cache_writes_keep_their_price_and_get_no_mark() {
        let scratch = scratch("hour-codex");
        let root = scratch.path();
        let store = root.join("codex");
        write(
            &store.join(format!(
                "sessions/2026/09/08/rollout-2026-09-08T09-00-00-{CODEX_ID}.jsonl"
            )),
            concat!(
                r#"{"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
                "\n",
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":2000,"cache_write_input_tokens":2000,"output_tokens":0}}}}"#,
                "\n"
            ),
        );
        let meta = format!(
            "schema=2\nseat.main=lead\nharness_session.main={CODEX_ID}\nagent_bin.main=codex\nconfig_home.main={}\n",
            store.display()
        );
        write(&root.join("sessions/live/meta"), &meta);
        let config = root.join("prices.ini");
        write(&config, "[prices]\nmine = gpt-5.6-sol,4,7,0,0\n");
        let book = prices::read(Some(&config), None).expect("override");
        let seen = look(root, &book);
        let seat = &seen.sessions[0].seats[0];
        let told = (seat.tokens.cache_write, seat.usd_micro, seat.approximate);
        assert_eq!(told, (2_000, Some(14_000), false));
    }

    // Catches: a total of 0.00 after paid headless jobs with no word about them,
    // the line for a person who has no fleet, changed bytes for a script or in
    // the hourly view, a help text that does not say it.
    #[test]
    fn the_table_says_that_headless_fleet_jobs_are_not_counted() {
        let scratch = scratch("fleet-note");
        let root = scratch.path();
        let run = |features: &str, args: &[&str]| {
            let config = format!("[workspace]\nmain = lead\n{features}");
            write(&root.join("config"), &config);
            let mut ae = crate::cli::ae();
            ae.env("HOME", root).env("AE_HOME", root);
            ae.env("CONFIG_FILE", root.join("config")).current_dir(root);
            let output = ae.args(args).output().expect("ae");
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            assert_eq!(output.status.code(), Some(0), "{args:?}: {stdout}");
            stdout
        };
        let [on, off] = ["[features]\nfleet = on\n", "[features]\nfleet = off\n"];
        let plain = run(off, &["usage"]);
        assert!(!plain.contains(NOTE), "{plain}");
        assert_eq!(run("", &["usage"]), plain);
        for args in [&["usage", "--json"][..], &["usage", "--hourly"]] {
            let out = run(on, args);
            assert!(!out.contains("not counted"), "{args:?}: {out}");
        }
        let dir = root.join("sessions/live");
        let meta =
            "schema=2\nsession=live\nseat.main=lead\nprofile.main=grok46\nagent_bin.main=grok\n";
        write(&dir.join("meta"), meta);
        let helper = run(on, &["_usage", dir.to_str().expect("path")]);
        assert!(helper.contains("fleet    total"), "SETUP: {helper}");
        assert!(!helper.contains("not counted"), "{helper}");
        assert_eq!(run(on, &["usage"]), format!("{plain}{NOTE}\n"));
        let help = run(off, &["--help"]);
        assert!(help.contains("ae fleet run jobs are not counted"), "{help}");
    }
}
