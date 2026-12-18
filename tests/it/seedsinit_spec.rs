//! Acceptance, issue 369 phase A: what `ae init` writes for the installed clients.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixture helpers require valid config and owned scratch setup"
)]

use super::Rig;

/// Every ruled seed and the client it needs.
const SEEDS: [(&str, &str); 20] = [
    ("fable52md", "claude"),
    ("fable52h", "claude"),
    ("opus55h", "claude"),
    ("opus55x", "claude"),
    ("sonnet55x", "claude"),
    ("haiku55h", "claude"),
    ("astra63x", "codex"),
    ("astra63h", "codex"),
    ("sol62x", "codex"),
    ("sol62h", "codex"),
    ("terra61x", "codex"),
    ("luna6x", "codex"),
    ("sol62orch", "codex"),
    ("luna6orch", "codex"),
    ("grok47h", "grok"),
    ("gemini4neonh", "agy"),
    ("gemini4hydrogenh", "agy"),
    ("opencode", "opencode"),
    ("gemini", "gemini"),
    ("emberx", "muse"),
];

const CLIENTS: [&str; 7] = [
    "claude", "codex", "grok", "agy", "opencode", "gemini", "muse",
];

fn initialized(tag: &str, tools: &[&str]) -> ae::config::IdentityConfig {
    let rig = Rig::new(tag, tools);
    let (code, stdout, stderr) = rig.run(&["init", "--yes"]);
    assert_eq!(code, Some(0), "{tools:?}: {stdout}{stderr}");
    let text = std::fs::read_to_string(&rig.config).expect("ae init wrote the config");
    ae::config::parse_identity(&text).expect("the written config is ordinary INI")
}

/// The seed rows of the written config: picks carry a dash, seeds never do.
fn seed_rows(config: &ae::config::IdentityConfig) -> Vec<&str> {
    let mut names: Vec<&str> = config
        .profiles
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !name.contains('-'))
        .collect();
    names.sort_unstable();
    names
}

fn client_rows(config: &ae::config::IdentityConfig) -> Vec<&str> {
    let mut names: Vec<&str> = config
        .clients
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    names.sort_unstable();
    names
}

fn wanted(tools: &[&str]) -> Vec<&'static str> {
    let mut names: Vec<&str> = SEEDS
        .iter()
        .filter(|(_, client)| tools.contains(client))
        .map(|(name, _)| *name)
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn init_writes_the_seeds_and_client_of_each_installed_client_alone() {
    for tool in CLIENTS {
        let config = initialized(&format!("seedsone-{tool}"), &[tool]);
        assert_eq!(seed_rows(&config), wanted(&[tool]), "{tool}");
        assert_eq!(client_rows(&config), [tool], "{tool}");
    }
}

#[test]
fn init_with_every_client_writes_every_seed() {
    let config = initialized("seedsall", &CLIENTS);
    assert_eq!(seed_rows(&config), wanted(&CLIENTS));
    let mut every: Vec<&str> = CLIENTS.to_vec();
    every.sort_unstable();
    assert_eq!(client_rows(&config), every);
}

#[test]
fn a_muse_only_machine_seats_the_ember_profile_solo() {
    let config = initialized("seedsmuse", &["muse"]);
    let roster: Vec<(&str, &str)> = config
        .roster
        .iter()
        .map(|(seat, profile)| (seat.as_str(), profile.as_str()))
        .collect();
    assert_eq!(roster, [("lead", "emberx"), ("orchestrator", "emberx")]);
}

#[test]
fn init_without_force_never_rewrites_an_existing_config() {
    let rig = Rig::new("seedskeep", &["claude", "codex"]);
    let mine = "# mine\n[profiles]\nmine = \"sleep 1\"\n";
    std::fs::create_dir_all(rig.config.parent().expect("a config directory")).expect("dir");
    std::fs::write(&rig.config, mine).expect("existing config");
    let (code, stdout, stderr) = rig.run(&["init", "--yes"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert_eq!(std::fs::read_to_string(&rig.config).expect("kept"), mine);
    let proposed = rig.config.with_file_name("config.proposed");
    let text = std::fs::read_to_string(&proposed).expect("the proposal beside it");
    assert!(text.contains("\nfable52h = \""), "{text}");
}
