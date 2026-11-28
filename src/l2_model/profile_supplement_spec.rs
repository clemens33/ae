//! S1 acceptance supplement. The S1 plan distinguishes descriptive spellings from adapter
//! readings and distinguishes a configured account path from the harness default.

use std::path::Path;

use super::{Fact, Source, adapter, facts};
use crate::config::parse_identity;
use crate::tool::ToolKind;

#[test]
fn facts_only_model_flags_reject_empty_dollar_and_control_values() {
    let config = parse_identity(
        "[profiles]\n\
         empty = grok --model=\n\
         dollar = grok --model 'grok-$PROFILE_MODEL'\n\
         control = grok --model 'grok-\tcontrol'\n\
         valid = grok --model=grok-4.6\n",
    )
    .expect("valid profile rows with simple commands");

    let mut wrongly_known = Vec::new();
    for name in ["empty", "dollar", "control"] {
        let held = facts(&config, name, None, None);
        assert!(held.simple, "{name} must reach the flag reader");
        if !matches!(held.model, Fact::Unknown(_)) {
            wrongly_known.push((name, held.model));
        }
    }
    assert!(
        wrongly_known.is_empty(),
        "invalid model words: {wrongly_known:?}"
    );
    assert_eq!(
        facts(&config, "valid", None, None).model,
        Fact::Known("grok-4.6".to_owned(), Source::Spelling)
    );
}

#[test]
fn adapter_projection_needs_two_candidates_for_ambiguity() {
    let grok = adapter("grok --model grok-4.6", ToolKind::Grok);
    assert!(matches!(grok.model, Fact::Unknown(_)), "{:?}", grok.model);
    assert!(matches!(grok.effort, Fact::Unknown(_)), "{:?}", grok.effort);
}

#[test]
fn native_adapter_keeps_its_legacy_empty_joined_model() {
    let claude = adapter("claude --model=", ToolKind::Claude);
    assert_eq!(
        claude.model,
        Fact::Known(String::new(), Source::AdapterFlag)
    );
}

#[test]
fn a_facts_only_model_does_not_satisfy_an_adapter_source_query() {
    let config =
        parse_identity("[profiles]\ng = grok --model grok-4.6\n").expect("valid profile row");
    let model = facts(&config, "g", None, None).model;
    assert_eq!(
        model.known_from(Source::Spelling).map(String::as_str),
        Some("grok-4.6")
    );
    assert_eq!(model.known_from(Source::AdapterFlag), None);
}

#[test]
fn an_open_code_model_with_an_empty_namespace_names_no_route() {
    let config = parse_identity("[profiles]\no = opencode --agent build --model /glm-5.3-flash\n")
        .expect("valid profile row");
    let held = facts(&config, "o", None, None);
    assert_eq!(
        held.model,
        Fact::Known("/glm-5.3-flash".to_owned(), Source::Spelling)
    );
    assert!(matches!(held.route, Fact::Unknown(_)), "{:?}", held.route);
}

#[test]
fn default_account_home_has_its_own_source_and_pane_variables_are_unknown() {
    let config = parse_identity(
        "[profiles]\n\
         default = codex -m gpt-6.1-sol\n\
         variable = CODEX_HOME=$PROFILE_ACCOUNT codex -m gpt-6.1-sol\n",
    )
    .expect("valid profile rows");
    let home = Some(Path::new("/operator"));
    assert_eq!(
        facts(&config, "default", None, home).home,
        Fact::Known(
            Path::new("/operator/.codex").to_path_buf(),
            Source::DefaultHome
        )
    );
    let variable = facts(&config, "variable", None, home);
    assert!(variable.simple);
    assert!(
        matches!(variable.home, Fact::Unknown(_)),
        "{:?}",
        variable.home
    );
}
