use super::{Fact, Source, facts, observed_lab};
use crate::config::parse_identity;

/// The exact catalog identity describes the configured route. It cannot
/// supply the declared or observed identity of any running incarnation.
#[test]
fn an_exact_model_claim_keeps_declared_and_observed_identity_separate() {
    let config = parse_identity(
        "[profiles]\nnear = codex -m gpt-6.2-sol-catalog-sentinel\n\
         alias = claude --model fable\n\
         wrong_harness = codex -m fable\n\
         no_word = codex\n",
    )
    .expect("valid configured profiles");
    let alias = facts(&config, "alias", None, None);
    assert!(matches!(
        alias.identity.claimed_lab,
        Fact::Known(ref held, Source::Catalog) if held == "Anthropic"
    ));
    assert!(matches!(alias.identity.declared_lab, Fact::Unknown(_)));
    assert!(matches!(alias.identity.observed, Fact::Unknown(_)));
    let wrong_harness = facts(&config, "wrong_harness", None, None);
    assert!(matches!(wrong_harness.model, Fact::Known(ref held, _) if held == "fable"));
    assert!(matches!(
        wrong_harness.identity.claimed_lab,
        Fact::Unknown(_)
    ));
    for name in ["near", "no_word"] {
        let profile = facts(&config, name, None, None);
        assert!(
            matches!(profile.identity.claimed_lab, Fact::Unknown(_)),
            "{name}"
        );
    }
}

/// The `opencode-go` row names `zhipuai/glm-5.3-flash` as its exact origin.
/// The same model word on a nonexistent route supplies no identity claim.
#[test]
fn the_exact_opencode_route_joins_without_rewriting_the_configured_word() {
    let config = parse_identity(
        r#"[profiles]
listed = "opencode --agent build --model opencode-go/glm-5.3-flash#max"
unknown = "opencode --agent build --model catalog-route-sentinel/glm-5.3-flash#max"
"#,
    )
    .expect("valid routed profiles");
    let listed = facts(&config, "listed", None, None);
    assert!(matches!(
        listed.model,
        Fact::Known(ref held, _) if held == "opencode-go/glm-5.3-flash#max"
    ));
    assert!(matches!(
        listed.route,
        Fact::Known(ref held, _) if held == "opencode-go"
    ));
    assert!(matches!(
        listed.identity.claimed_lab,
        Fact::Known(ref held, Source::Catalog) if held == "Zhipu AI"
    ));

    let unknown = facts(&config, "unknown", None, None);
    assert!(matches!(unknown.identity.claimed_lab, Fact::Unknown(_)));
}

#[test]
fn the_live_muse_provider_claim_matches_its_exact_native_pair() {
    let config = parse_identity(
        "[profiles]\nmuse_profile = muse --provider meta --model muse-spark-1.3 --reasoning-effort max\n",
    )
    .expect("valid Muse profile");
    let profile = facts(&config, "muse_profile", None, None);
    assert!(matches!(profile.route, Fact::Known(ref held, _) if held == "meta"));
    assert!(matches!(
        profile.identity.claimed_lab,
        Fact::Known(ref held, Source::Catalog) if held == "Meta"
    ));
}

#[test]
fn a_mismatched_or_unknown_muse_provider_cannot_claim_the_bare_model() {
    let config = parse_identity(
        "[profiles]\nwrong = muse --provider google --model muse-spark-1.3\n\
         unknown = muse --provider catalog-route-sentinel --model muse-spark-1.3\n",
    )
    .expect("valid provider-qualified profiles");
    for (name, provider) in [("wrong", "google"), ("unknown", "catalog-route-sentinel")] {
        let profile = facts(&config, name, None, None);
        assert!(matches!(profile.model, Fact::Known(ref held, _) if held == "muse-spark-1.3"));
        assert!(matches!(profile.route, Fact::Known(ref held, _) if held == provider));
        assert!(
            matches!(profile.identity.claimed_lab, Fact::Unknown(_)),
            "{name}"
        );
    }
}

/// The dated word belongs to actual transcript evidence. The bare launch
/// alias does not supply a model ID for that evidence.
#[test]
fn observed_lab_uses_only_exact_native_ids_and_the_named_transcript_alias() {
    for (id, expected) in [
        ("claude-fable-5-1-20260901", Some("Anthropic")),
        ("claude-fable-5-1-20260902", None),
        ("fable", None),
        ("grok-4.6", Some("xAI")),
        ("grok-4.6-catalog-sentinel", None),
        ("muse-spark-1.3", Some("Meta")),
        ("muse-spark-1.4", None),
    ] {
        assert_eq!(observed_lab(id), expected, "{id}");
    }
}
