//! Acceptance: `ae init` offers further account homes, one client row each.
//!
//! A home is `$HOME/.claude-<s>` or `$HOME/.codex-<s>`: a real directory holding
//! non-credential state for an installed tool, with `<s>` safe as a client name.
//! Default homes and homes holding only credentials are never offered.
//! Nothing is added without a yes.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixture helpers require valid config and owned scratch setup"
)]

use super::Rig;
use super::initroles_spec::{answer, start_init, tmux, wait_prompt};

/// The flags that leave only the home questions open.
const ROLES_DECIDED: [&str; 7] = [
    "--lead",
    "opus55x",
    "--colead",
    "sol62x",
    "--no-orchestrator",
    "--palette",
    "a",
];

/// Make `$HOME/<dir>` and put `marker` in it; a marker ending in `/` is a directory.
fn home_with(rig: &Rig, dir: &str, marker: &str) {
    let dir = rig.scratch.join("home").join(dir);
    std::fs::create_dir_all(&dir).expect("home dir");
    if let Some(sub) = marker.strip_suffix('/') {
        std::fs::create_dir_all(dir.join(sub)).expect("marker dir");
    } else if !marker.is_empty() {
        std::fs::write(dir.join(marker), b"{}\n").expect("marker file");
    }
}

/// Every kind of neighbour that must not be offered.
fn ineligible(rig: &Rig) {
    home_with(rig, ".claude", "projects/");
    home_with(rig, ".codex", "sessions/");
    home_with(rig, ".claude-empty", "");
    home_with(rig, ".claude-wrong", "config.toml");
    home_with(rig, ".codex-wrong", "projects/");
    home_with(rig, ".claude-two.dots", "projects/");
    home_with(rig, ".claude-sp ace", "history.jsonl");
    home_with(rig, ".claude-z-account", ".claude.json");
    home_with(rig, ".claude-z-credential", ".credentials.json");
    home_with(rig, ".codex-z-auth", "auth.json");
    let home = rig.scratch.join("home");
    std::fs::write(home.join(".claude-file"), b"{}\n").expect("plain file");
    std::os::unix::fs::symlink(home.join(".claude"), home.join(".claude-link"))
        .expect("link to the default home");
}

const NEVER_OFFERED: [&str; 10] = [
    "claude-empty",
    "claude-wrong",
    "codex-wrong",
    "claude-two",
    "claude-sp",
    "claude-file",
    "claude-link",
    "claude-z-account",
    "claude-z-credential",
    "codex-z-auth",
];

fn screen(rig: &Rig) -> String {
    tmux(
        rig,
        &["capture-pane", "-p", "-J", "-t", "ui:0.0", "-S", "-200"],
    )
}

fn home_rows(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.contains("config_home=") && !line.starts_with('#'))
        .collect()
}

#[test]
fn eligible_homes_are_asked_in_name_order_and_only_a_yes_adds_a_client() {
    let rig = Rig::new("homes-offer", &["claude", "codex"]);
    home_with(&rig, ".codex-work", "history.jsonl");
    home_with(&rig, ".claude-b", "projects/");
    home_with(&rig, ".claude-a", "history.jsonl");
    home_with(&rig, ".codex-old", "sessions/");
    home_with(&rig, ".claude-c", "projects/");
    ineligible(&rig);

    start_init(&rig, &ROLES_DECIDED);
    for (client, reply) in [
        ("claude-a", "y"),
        ("claude-b", ""),
        ("claude-c", "n"),
        ("codex-old", "y"),
        ("codex-work", "y"),
    ] {
        answer(&rig, client, reply);
    }
    wait_prompt(&rig, "Wrote config to");

    let seen = screen(&rig);
    assert_eq!(seen.matches("[y/N]").count(), 5, "{seen}");
    let order: Vec<usize> = [
        ".claude-a",
        ".claude-b",
        ".claude-c",
        ".codex-old",
        ".codex-work",
    ]
    .into_iter()
    .map(|dir| seen.find(dir).expect("asked home"))
    .collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{seen}");
    for name in NEVER_OFFERED {
        assert!(!seen.contains(name), "{name} was offered: {seen}");
    }

    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert_eq!(
        home_rows(&text),
        [
            "claude-a = claude config_home=$HOME/.claude-a",
            "codex-old = codex config_home=$HOME/.codex-old",
            "codex-work = codex config_home=$HOME/.codex-work",
        ],
        "{text}"
    );
    let config = ae::config::parse_identity(&text).expect("the written config parses");
    for name in ["claude-a", "codex-old", "codex-work"] {
        assert!(
            config.clients.iter().any(|(label, _)| label == name),
            "{name}: {text}"
        );
    }
}

#[test]
fn a_home_of_a_tool_that_is_not_installed_is_not_asked() {
    let rig = Rig::new("homes-absent-tool", &["claude"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    home_with(&rig, ".codex-work", "history.jsonl");
    start_init(
        &rig,
        &[
            "--lead",
            "opus55x",
            "--solo",
            "--no-orchestrator",
            "--palette",
            "a",
        ],
    );
    answer(&rig, "claude-a", "y");
    wait_prompt(&rig, "Wrote config to");
    let seen = screen(&rig);
    assert!(!seen.contains("codex-work"), "{seen}");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert_eq!(
        home_rows(&text),
        ["claude-a = claude config_home=$HOME/.claude-a"]
    );
}

#[test]
fn without_a_person_to_ask_no_home_is_added() {
    let rig = Rig::new("homes-yes", &["claude", "codex"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    home_with(&rig, ".codex-work", "history.jsonl");

    // No terminal and no `--yes`: a preview only, with no question and no row.
    let (code, out, err) = rig.run(&["init"]);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(err.contains("rerun with --yes"), "{err}");
    assert!(!rig.config.exists());
    assert!(!out.contains("[y/N]"), "{out}");
    assert!(home_rows(&out).is_empty(), "{out}");

    // A terminal with `--yes`: nothing is asked and nothing is added.
    start_init(&rig, &["--yes"]);
    wait_prompt(&rig, "Wrote config to");
    let seen = screen(&rig);
    assert!(!seen.contains("[y/N]"), "{seen}");
    let text = std::fs::read_to_string(&rig.config).expect("published config");
    assert!(home_rows(&text).is_empty(), "{text}");
}

#[test]
fn an_answer_that_is_neither_yes_nor_no_writes_nothing() {
    let rig = Rig::new("homes-unclear", &["claude", "codex"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    start_init(&rig, &ROLES_DECIDED);
    answer(&rig, "claude-a", "maybe");
    wait_prompt(&rig, "config was not written");
    assert!(!rig.config.exists());
}
