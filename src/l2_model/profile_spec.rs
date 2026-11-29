//! S1 acceptance. Oracles: issue #257's 2026-11-08 owner ruling, design §3,
//! documented Grok and `OpenCode` syntax, and the measured Agy/Muse argv in
//! research §5. The literal expected values are independent of the parser.

use std::path::Path;

use super::{Fact, Source, facts, observed};
use crate::config::parse_identity;
use crate::meta::Meta;
use crate::tool::ToolKind;

#[test]
fn the_configured_argv_is_described_for_all_four_facts_only_harnesses() {
    let config = parse_identity(
        r#"[profiles]
g = grok --always-approve -m grok-4.6 --effort high
m = muse --provider meta --model muse-spark-1.3 --reasoning-effort minimal
a = agy --model gemini-4-argon-high
o = "opencode --agent build --model opencode-go/glm-5.3-flash#max"
"#,
    )
    .expect("valid configured commands");
    let rows = [
        ("g", ToolKind::Grok, "grok-4.6", "high"),
        ("m", ToolKind::Muse, "muse-spark-1.3", "minimal"),
        ("a", ToolKind::Agy, "gemini-4-argon-high", "high"),
        (
            "o",
            ToolKind::OpenCode,
            "opencode-go/glm-5.3-flash#max",
            "max",
        ),
    ];
    let misses: Vec<_> = rows
        .into_iter()
        .filter_map(|(name, harness, model, effort)| {
            let held = facts(&config, name, None, None);
            let matches = matches!(held.harness, Fact::Known(value, Source::Binary) if value == harness)
                && matches!(held.model, Fact::Known(ref value, Source::Spelling) if value == model)
                && matches!(held.effort, Fact::Known(ref value, Source::Spelling) if value == effort);
            (!matches).then_some((name, held.model, held.effort))
        })
        .collect();
    assert!(
        misses.is_empty(),
        "facts-only argv not recognized: {misses:?}"
    );
}

#[test]
fn open_code_route_and_effort_come_from_the_single_model_word() {
    let config = parse_identity(
        r#"[profiles]
go = "opencode --agent build --model opencode-go/glm-5.3-flash#max"
other = "opencode --agent build -m openrouter/deepseek/deepseek-v4.1-flash"
default = "opencode --agent build --model opencode-go/glm-5.3-flash#default"
dup = "opencode --agent build -m opencode-go/x#high --model openrouter/y#max"
m = muse --provider meta --model muse-spark-1.3
"#,
    )
    .expect("valid configured commands");
    let go = facts(&config, "go", None, None);
    let other = facts(&config, "other", None, None);
    let default = facts(&config, "default", None, None);
    let dup = facts(&config, "dup", None, None);
    let muse = facts(&config, "m", None, None);

    assert!(matches!(go.route, Fact::Known(value, Source::Spelling) if value == "opencode-go"));
    assert!(matches!(other.route, Fact::Known(value, Source::Spelling) if value == "openrouter"));
    assert!(matches!(muse.route, Fact::Known(value, Source::Spelling) if value == "meta"));
    assert!(matches!(other.effort, Fact::Unknown(_)));
    assert!(matches!(
        default.model,
        Fact::Known(value, Source::Spelling) if value == "opencode-go/glm-5.3-flash#default"
    ));
    assert!(matches!(default.effort, Fact::Unknown(_)));
    assert!(matches!(dup.model, Fact::Ambiguous(_)));
    assert!(!matches!(dup.route, Fact::Known(_, _)));
    assert!(!matches!(dup.effort, Fact::Known(_, _)));
}

#[test]
fn missing_argv_values_stay_unknown() {
    let config = parse_identity(
        "[profiles]\nflagless = agy\nmissing = grok --model\n\
         after = grok -- --model not-a-pin --effort high\n",
    )
    .expect("valid configured profile rows");
    for name in ["flagless", "missing", "after", "nonexistent"] {
        let held = facts(&config, name, None, None);
        assert!(matches!(held.model, Fact::Unknown(_)), "{name}");
        assert!(matches!(held.effort, Fact::Unknown(_)), "{name}");
    }
}

#[test]
fn duplicate_argv_values_list_candidates_without_a_winner() {
    let config = parse_identity(
        "[profiles]\n\
         native = codex -m gpt-6.1-sol --model gpt-6-astra -c model_reasoning_effort=high -c model_reasoning_effort=xhigh\n\
         extra = muse --model muse-spark-1.3 --model muse-wonder-1.0 --reasoning-effort low --reasoning-effort max\n",
    )
    .expect("valid configured profile rows");

    for (name, models, efforts) in [
        ("native", ["gpt-6-astra", "gpt-6.1-sol"], ["high", "xhigh"]),
        (
            "extra",
            ["muse-spark-1.3", "muse-wonder-1.0"],
            ["low", "max"],
        ),
    ] {
        let held = facts(&config, name, None, None);
        let Fact::Ambiguous(mut model_values) = held.model else {
            panic!(
                "{name}: expected ambiguous model candidates, got {:?}",
                held.model
            );
        };
        let Fact::Ambiguous(mut effort_values) = held.effort else {
            panic!(
                "{name}: expected ambiguous effort candidates, got {:?}",
                held.effort
            );
        };
        model_values.sort_unstable();
        effort_values.sort_unstable();
        assert_eq!(model_values, models, "{name}");
        assert_eq!(effort_values, efforts, "{name}");
    }
}

#[test]
fn same_harness_client_override_changes_the_account_axes_only() {
    let config = parse_identity(
        "[clients]\ndefault = codex config_home=$HOME/.codex-default\n\
         separate = /opt/codex config_home=$HOME/.codex-separate\n\
         [profiles]\np = default -m gpt-6.1-sol -c model_reasoning_effort=xhigh\n",
    )
    .expect("valid client and profile rows");
    let home = Some(Path::new("/operator"));
    let original = facts(&config, "p", None, home);
    let switched = facts(&config, "p", Some("separate"), home);
    assert!(
        matches!(&original.client, Fact::Known(value, Source::LaunchWord) if value == "default")
    );
    assert!(
        matches!(&switched.client, Fact::Known(value, Source::Override) if value == "separate")
    );

    for (held, path) in [
        (original, "/operator/.codex-default"),
        (switched, "/operator/.codex-separate"),
    ] {
        assert!(matches!(
            held.harness,
            Fact::Known(ToolKind::Codex, Source::Binary)
        ));
        assert!(
            matches!(held.home, Fact::Known(value, Source::AccountVariable) if value == Path::new(path))
        );
        assert!(
            matches!(held.model, Fact::Known(value, Source::AdapterFlag) if value == "gpt-6.1-sol")
        );
        assert!(matches!(held.effort, Fact::Known(value, Source::AdapterFlag) if value == "xhigh"));
    }
}

#[test]
fn a_missing_or_cross_harness_override_does_not_describe_an_effective_account() {
    let config = parse_identity(
        "[clients]\ncross = claude config_home=$HOME/.claude-other\n\
         [profiles]\np = codex -m gpt-6.1-sol -c model_reasoning_effort=xhigh\n",
    )
    .expect("valid client and profile rows");

    for label in ["cross", "missing"] {
        let refused = facts(&config, "p", Some(label), Some(Path::new("/operator")));
        assert!(!matches!(refused.harness, Fact::Known(_, _)), "{label}");
        assert!(!matches!(refused.home, Fact::Known(_, _)), "{label}");
    }
}

#[test]
fn a_catalog_claim_stays_separate_from_each_incarnations_observed_meta() {
    let config = parse_identity("[profiles]\np = codex -m gpt-6.2-sol\n").expect("valid profile");
    let profile = facts(&config, "p", None, None);
    assert!(matches!(profile.model, Fact::Known(value, _) if value == "gpt-6.2-sol"));
    assert!(matches!(
        profile.identity.claimed_lab,
        Fact::Known(ref held, Source::Catalog) if held == "OpenAI"
    ));
    assert!(matches!(profile.identity.declared_lab, Fact::Unknown(_)));
    assert!(matches!(profile.identity.observed, Fact::Unknown(_)));

    let meta = Meta::parse(concat!(
        "schema=2\nseat.main=lead\nprofile.main=p\nagent_bin.main=codex\n",
        "seat.worker.0=colead\nprofile.worker.0=p\nagent_bin.worker.0=codex\n",
        "seat.spawned.0=third\nprofile.spawned.0=p\nagent_bin.spawned.0=codex\n",
        "observed_model.main=gpt-6.1-sol\nobserved_model_pin.main=gpt-6.2-sol\n",
        "observed_effort.main=high\nobserved_effort_pin.main=xhigh\n",
        "observed_model.worker.0=gpt-6-astra\nobserved_model_pin.worker.0=gpt-6.2-sol\n",
        "observed_model.spawned.0=gpt-6.1-sol\nobserved_model.spawned.0=gpt-6-astra\n",
        "launch_time.main=1795856000\n",
    ));
    for (slot, model, effort) in [
        ("main", "gpt-6.1-sol", Some(("high", "xhigh"))),
        ("worker.0", "gpt-6-astra", None),
    ] {
        let Fact::Known(seat, _) = observed(&meta, slot) else {
            panic!("{slot}: a valid drift record must be described");
        };
        assert_eq!(seat.pair.model, model, "{slot}");
        assert_eq!(
            seat.pair.model_pin.as_deref(),
            Some("gpt-6.2-sol"),
            "{slot}"
        );
        assert_eq!(
            seat.pair
                .effort
                .map(|(drawn, pin)| (drawn.word(), pin.word())),
            effort,
            "{slot}",
        );
        assert!(matches!(seat.at, Fact::Unknown(_)), "{slot}");
    }
    assert!(matches!(observed(&meta, "spawned.0"), Fact::Unknown(_)));
    assert!(matches!(observed(&meta, "spawned.1"), Fact::Unknown(_)));
}
