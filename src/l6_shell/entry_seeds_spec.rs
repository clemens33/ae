//! Acceptance, issue 369 phase A: the profiles ae seeds. Requirements: the ruled seed list
//! (slice plan), the `[clients]` and `[roster]` grammar, and the closed footer lists that
//! `harness_state` reads a seat's model from.

use super::DEFAULT_CONFIG;
use crate::catalog::{self, Join, Request};
use crate::config::{IdentityConfig, parse_identity};
use crate::harness_state::current_identity;
use crate::profile::{Fact, facts};
use crate::tool::ToolKind;

/// One ruled seed: name, command, harness, configured model word, configured effort.
type Seed = (
    &'static str,
    &'static str,
    ToolKind,
    Option<&'static str>,
    Option<&'static str>,
);

macro_rules! claude {
    ($model:literal, $effort:literal) => {
        concat!(
            "claude --permission-mode bypassPermissions --model ",
            $model,
            " --effort ",
            $effort
        )
    };
}

macro_rules! codex {
    ($model:literal, $effort:literal) => {
        concat!(
            "codex --yolo -m ",
            $model,
            " -c model_reasoning_effort=",
            $effort
        )
    };
}

const SEEDS: [Seed; 20] = [
    (
        "fable52md",
        claude!("claude-fable-5-2", "medium"),
        ToolKind::Claude,
        Some("claude-fable-5-2"),
        Some("medium"),
    ),
    (
        "fable52h",
        claude!("claude-fable-5-2", "high"),
        ToolKind::Claude,
        Some("claude-fable-5-2"),
        Some("high"),
    ),
    (
        "opus55h",
        claude!("claude-opus-5-5", "high"),
        ToolKind::Claude,
        Some("claude-opus-5-5"),
        Some("high"),
    ),
    (
        "opus55x",
        claude!("claude-opus-5-5", "xhigh"),
        ToolKind::Claude,
        Some("claude-opus-5-5"),
        Some("xhigh"),
    ),
    (
        "sonnet55x",
        claude!("claude-sonnet-5-5", "xhigh"),
        ToolKind::Claude,
        Some("claude-sonnet-5-5"),
        Some("xhigh"),
    ),
    (
        "haiku55h",
        claude!("claude-haiku-5-5", "high"),
        ToolKind::Claude,
        Some("claude-haiku-5-5"),
        Some("high"),
    ),
    (
        "astra63x",
        codex!("gpt-6.3-astra", "xhigh"),
        ToolKind::Codex,
        Some("gpt-6.3-astra"),
        Some("xhigh"),
    ),
    (
        "astra63h",
        codex!("gpt-6.3-astra", "high"),
        ToolKind::Codex,
        Some("gpt-6.3-astra"),
        Some("high"),
    ),
    (
        "sol62x",
        codex!("gpt-6.2-sol", "xhigh"),
        ToolKind::Codex,
        Some("gpt-6.2-sol"),
        Some("xhigh"),
    ),
    (
        "sol62h",
        codex!("gpt-6.2-sol", "high"),
        ToolKind::Codex,
        Some("gpt-6.2-sol"),
        Some("high"),
    ),
    (
        "terra61x",
        codex!("gpt-6.1-terra", "xhigh"),
        ToolKind::Codex,
        Some("gpt-6.1-terra"),
        Some("xhigh"),
    ),
    (
        "luna6x",
        codex!("gpt-6-luna", "xhigh"),
        ToolKind::Codex,
        Some("gpt-6-luna"),
        Some("xhigh"),
    ),
    (
        "sol62orch",
        "codex -m gpt-6.2-sol -c model_reasoning_effort=medium -a never",
        ToolKind::Codex,
        Some("gpt-6.2-sol"),
        Some("medium"),
    ),
    (
        "luna6orch",
        "codex -m gpt-6-luna -c model_reasoning_effort=xhigh -a never",
        ToolKind::Codex,
        Some("gpt-6-luna"),
        Some("xhigh"),
    ),
    (
        "grok47h",
        "grok --always-approve -m grok-4.7 --effort high",
        ToolKind::Grok,
        Some("grok-4.7"),
        Some("high"),
    ),
    (
        "gemini4neonh",
        "agy --dangerously-skip-permissions --model gemini-4-neon-high",
        ToolKind::Agy,
        Some("gemini-4-neon-high"),
        Some("high"),
    ),
    (
        "gemini4hydrogenh",
        "agy --dangerously-skip-permissions --model gemini-4-hydrogen-high",
        ToolKind::Agy,
        Some("gemini-4-hydrogen-high"),
        Some("high"),
    ),
    ("opencode", "opencode", ToolKind::OpenCode, None, None),
    ("gemini", "gemini", ToolKind::Gemini, None, None),
    (
        "emberx",
        "muse --provider meta --model muse-ember-1.0 --reasoning-effort xhigh --contributor-mode off --yolo",
        ToolKind::Muse,
        Some("muse-ember-1.0"),
        Some("xhigh"),
    ),
];

fn seeded() -> IdentityConfig {
    parse_identity(DEFAULT_CONFIG).expect("the seeded config is ordinary INI")
}

#[test]
fn the_seeded_profiles_are_exactly_the_ruled_set() {
    let config = seeded();
    let mut actual: Vec<(&str, &str)> = config
        .profiles
        .iter()
        .map(|(name, command)| (name.as_str(), command.as_str()))
        .collect();
    let mut wanted: Vec<(&str, &str)> = SEEDS.iter().map(|seed| (seed.0, seed.1)).collect();
    actual.sort_unstable();
    wanted.sort_unstable();
    assert_eq!(actual, wanted);
}

#[test]
fn every_seed_is_one_simple_command_stating_its_harness_model_and_effort() {
    let config = seeded();
    for (name, _, tool, model, effort) in SEEDS {
        let found = facts(&config, name, None, None);
        assert!(found.simple, "{name} is not one simple command");
        assert_eq!(found.harness.known(), Some(&tool), "{name} harness");
        if let Some(model) = model {
            assert_eq!(
                found.model.known().map(String::as_str),
                Some(model),
                "{name} model"
            );
        }
        if let Some(effort) = effort {
            assert_eq!(
                found.effort.known().map(String::as_str),
                Some(effort),
                "{name} effort"
            );
        } else {
            assert!(
                matches!(found.effort, Fact::Unknown(_)),
                "{name} states no effort: {:?}",
                found.effort
            );
        }
    }
}

#[test]
fn every_seeded_model_has_one_native_catalog_row_listing_its_effort() {
    for (name, _, tool, model, effort) in SEEDS {
        let (Some(model), Some(effort)) = (model, effort) else {
            continue;
        };
        // agy spells the effort as the id's last part; the catalog names the model without it.
        let id = if tool == ToolKind::Agy {
            model
                .strip_suffix(effort)
                .and_then(|base| base.strip_suffix('-'))
                .expect("agy seed ids end in their effort")
        } else {
            model
        };
        let Join::One(row) = catalog::join(Request::Native(id)) else {
            panic!("{name}: {id} has no single native catalog row");
        };
        assert!(
            row.efforts.contains(&effort),
            "{name}: {id} lists {:?}, not {effort}",
            row.efforts
        );
    }
}

#[test]
fn every_seed_names_a_declared_client_and_no_local_or_twin_route() {
    let config = seeded();
    let clients: Vec<&str> = config
        .clients
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    for (name, command) in &config.profiles {
        let executable = command.split_whitespace().next().unwrap_or_default();
        assert!(
            clients.contains(&executable),
            "{name} names no [clients] row"
        );
        assert!(!name.contains('-'), "{name}: generated picks own the dash");
        for barred in [
            "config_home",
            "openrouter",
            "github-copilot",
            "-contributor ",
            "free",
        ] {
            assert!(!command.contains(barred), "{name} carries {barred}");
        }
        assert!(
            !command.ends_with("-contributor"),
            "{name} routes to a contributor model"
        );
    }
}

#[test]
fn the_first_start_roster_seats_two_providers_and_a_strong_orchestrator() {
    let config = seeded();
    let roster: Vec<(&str, &str)> = config
        .roster
        .iter()
        .map(|(seat, profile)| (seat.as_str(), profile.as_str()))
        .collect();
    assert_eq!(
        roster,
        [("lead", "fable52h"), ("orchestrator", "sol62orch")]
    );
    assert_eq!(config.main.as_deref(), Some("lead"));
    assert_eq!(config.workers, None);
    assert_eq!(
        crate::config::workspace_key_in(std::path::Path::new("config"), DEFAULT_CONFIG, "layout")
            .ok()
            .flatten()
            .as_deref(),
        Some("lead-solo")
    );
    let lead = facts(&config, "fable52h", None, None);
    assert_eq!(lead.harness.known(), Some(&ToolKind::Claude));
}

/// The footer lists are CLOSED: a seeded model they do not know reads as unknown forever.
#[test]
fn every_seeded_claude_and_codex_model_is_read_from_its_pane_footer() {
    let labels = [
        ("claude-fable-5-2", "Fable 5.2"),
        ("claude-opus-5-5", "Opus 5.5"),
        ("claude-sonnet-5-5", "Sonnet 5.5"),
        ("claude-haiku-5-5", "Haiku 5.5"),
    ];
    for (name, _, tool, model, effort) in SEEDS {
        let (Some(model), Some(effort)) = (model, effort) else {
            continue;
        };
        let (capture, drawn) = match tool {
            ToolKind::Claude => {
                let (_, label) = labels
                    .iter()
                    .find(|(id, _)| *id == model)
                    .expect("every seeded claude id has its footer label here");
                (
                    format!(
                        "────\n❯\n────\n  🧠 {label} ({effort})  📁 ae\n  ⏵⏵ bypass permissions on\n"
                    ),
                    (*label).to_owned(),
                )
            }
            ToolKind::Codex => (
                format!("› Ask Codex to do anything\n\n  {model} {effort} · ~/ae\n"),
                model.to_owned(),
            ),
            _ => continue,
        };
        let read = current_identity(&capture, tool);
        assert_eq!(read.model.as_deref(), Some(drawn.as_str()), "{name}");
        assert_eq!(read.effort.as_deref(), Some(effort), "{name}");
    }
}
