//! Acceptance: `ae init` offers further account homes, one client row each.
//!
//! A home is `$HOME/.claude-<s>` or `$HOME/.codex-<s>`: a real directory holding
//! non-credential state for an installed tool, with `<s>` safe as a client name.
//! Default homes and homes holding only credentials are never offered.
//! Nothing is added without a yes. `y`, `yes`, `n` and `no` count in any letter case.
//! Each added account comes with a start that works: `ae <name> --lead <profile>@<client>`.
//! It keeps the profile of the chosen lead when that lead runs on the same harness.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixture helpers require valid config and owned scratch setup"
)]

use super::Rig;
use super::initroles_spec::{agree, answer, start_init, tmux, wait_prompt};

/// The flags that leave only the home questions open.
const ROLES_DECIDED: [&str; 7] = [
    "--lead",
    "opus56x",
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

/// All that `ae init` wrote, once it has ended.
fn ended(rig: &Rig) -> String {
    let dead = ["display-message", "-p", "-t", "ui:0.0", "#{pane_dead}"];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while tmux(rig, &dead).trim() != "1" {
        assert!(
            std::time::Instant::now() < deadline,
            "init did not end: {}",
            screen(rig)
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    screen(rig)
}

/// The profile and the client of each `ae <name> --lead <profile>@<client>` in `seen`.
fn starts(seen: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = seen.split_whitespace().collect();
    words
        .windows(4)
        .filter(|four| four[0].ends_with("ae") && four[2] == "--lead")
        .filter_map(|four| {
            four[3]
                .trim_matches(|sign: char| !sign.is_ascii_alphanumeric())
                .split_once('@')
        })
        .map(|(profile, client)| (profile.to_owned(), client.to_owned()))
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
    agree(&rig);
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
            "opus56x",
            "--solo",
            "--no-orchestrator",
            "--palette",
            "a",
        ],
    );
    agree(&rig);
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
fn yes_and_no_count_as_letters_or_words_in_any_case() {
    let rig = Rig::new("homes-words", &["claude", "codex"]);
    let replies = [
        ("claude-a", "Y", true),
        ("claude-b", "N", false),
        ("claude-c", "yes", true),
        ("claude-d", "no", false),
        ("claude-e", "YES", true),
        ("claude-f", "No", false),
    ];
    for (client, _, _) in replies {
        home_with(&rig, &format!(".{client}"), "history.jsonl");
    }
    start_init(&rig, &ROLES_DECIDED);
    agree(&rig);
    for (client, reply, _) in replies {
        answer(&rig, client, reply);
    }
    wait_prompt(&rig, "Wrote config to");

    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    let added: Vec<String> = replies
        .into_iter()
        .filter(|(_, _, yes)| *yes)
        .map(|(client, _, _)| format!("{client} = claude config_home=$HOME/.{client}"))
        .collect();
    assert_eq!(home_rows(&text), added, "{text}");
}

#[test]
fn each_added_account_comes_with_a_lead_start_that_works() {
    let rig = Rig::new("homes-start", &["claude", "codex"]);
    for dir in [".claude-a", ".claude-b", ".codex-work"] {
        home_with(&rig, dir, "history.jsonl");
    }
    // The only Codex profile chosen here is the orchestrator's, which is none for a lead.
    start_init(
        &rig,
        &[
            "--lead",
            "opus56x",
            "--solo",
            "--orchestrator",
            "sol62orch",
            "--palette",
            "a",
        ],
    );
    agree(&rig);
    for (client, reply) in [("claude-a", "y"), ("claude-b", "n"), ("codex-work", "y")] {
        answer(&rig, client, reply);
    }

    let seen = ended(&rig);
    let offered = starts(&seen);
    let clients: Vec<&str> = offered.iter().map(|(_, client)| client.as_str()).collect();
    assert_eq!(clients, ["claude-a", "codex-work"], "{seen}");
    assert!(seen.rfind("[y/N]") < seen.find("--lead"), "{seen}");

    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    let config = ae::config::parse_identity(&text).expect("the written config parses");
    assert_eq!(config.roster_profile("lead"), Some("opus56x"), "{text}");
    assert_eq!(offered[0].0, "opus56x", "{seen}");
    let home = rig.scratch.join("home");
    for (profile, client) in &offered {
        // A launch resolves the pair like this and refuses two different harnesses.
        let start = config
            .command_with_client(profile, client, Some(&home))
            .expect("the written config knows the profile and the client");
        let account = config.client(client).expect("the added client");
        assert_eq!(start.original_binary, account.executable, "{profile}");
        let command = start.command.as_str();
        let store = home.join(format!(".{client}")).display().to_string();
        assert!(command.contains(&store), "{command}");
        // `-a never` marks the seat of an orchestrator.
        assert!(!command.contains("-a never"), "{command}");
    }
}

/// The start of each added account stays, and the next command is the last line of all.
#[test]
fn the_next_command_stands_below_the_added_accounts() {
    let rig = Rig::new("homes-next", &["claude", "codex"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    start_init(&rig, &ROLES_DECIDED);
    agree(&rig);
    answer(&rig, "claude-a", "y");
    let seen = ended(&rig);
    let (_, said) = seen
        .split_once("Wrote config to ")
        .expect("a written config");
    // tmux itself writes the last row when the command of the pane has ended.
    let rows: Vec<&str> = said
        .lines()
        .skip(1)
        .map(str::trim_end)
        .filter(|row| !row.is_empty() && !row.starts_with("Pane is dead"))
        .collect();
    assert_eq!(
        rows,
        [
            "Lead: opus56x (the agent you talk to)",
            "Colead: sol62x (a second lead that shares the work)",
            "Orchestrator: none (coordinates your sessions)",
            "Palette: a",
            "Start a lead on claude-a: ae claude-a --lead opus56x@claude-a",
            "Next, in your project folder: ae <name>",
        ],
        "{seen}"
    );
}

#[test]
fn a_forced_replacement_starts_the_lead_picked_at_the_terminal() {
    let rig = Rig::new("homes-force", &["claude"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    let dir = rig.config.parent().expect("config directory");
    std::fs::create_dir_all(dir).expect("config directory");
    std::fs::write(&rig.config, b"# mine\n").expect("existing config");
    start_init(
        &rig,
        &["--force", "--solo", "--no-orchestrator", "--palette", "a"],
    );
    for (prompt, reply) in [
        ("Lead harness", ""),
        ("Lead model", ""),
        ("Lead effort", "xhigh"),
        ("May agents run commands", "yes"),
        ("claude-a", "y"),
    ] {
        answer(&rig, prompt, reply);
    }

    let seen = ended(&rig);
    assert!(seen.contains("Replaced config at"), "{seen}");
    let text = std::fs::read_to_string(&rig.config).expect("replaced config");
    let config = ae::config::parse_identity(&text).expect("the written config parses");
    let lead = config.roster_profile("lead").expect("a lead").to_owned();
    assert_eq!(starts(&seen), [(lead, "claude-a".to_owned())], "{seen}");
}

#[test]
fn three_answers_that_are_neither_yes_nor_no_write_nothing() {
    let rig = Rig::new("homes-unclear", &["claude", "codex"]);
    home_with(&rig, ".claude-a", "history.jsonl");
    start_init(&rig, &ROLES_DECIDED);
    agree(&rig);
    answer(&rig, "claude-a", "maybe");
    for word in ["perhaps", "later"] {
        // The terminal keeps what is typed until ae asks again.
        answer(&rig, "[y/N]:", word);
    }
    wait_prompt(&rig, "config was not written");
    assert!(!rig.config.exists());
}
