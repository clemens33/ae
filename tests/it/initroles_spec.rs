//! Independent acceptance: each init role selects harness, model and effort.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixture helpers require valid config and owned scratch setup"
)]

use super::Rig;

fn command(text: &str, role: &str) -> Vec<String> {
    let config = ae::config::parse_identity(text).expect("ordinary INI identity config");
    let (_, profile) = config
        .roster
        .iter()
        .find(|(name, _)| name == role)
        .expect("role bound");
    let command = config
        .command(profile, None)
        .expect("resolvable profile")
        .expect("defined profile");
    ae::launch_cmd::lex_simple_command(command.as_str())
        .expect("one simple launch command")
        .words
}

fn assert_role(text: &str, role: &str, harness: &str, model: &str, effort: &str) {
    let words = command(text, role);
    assert_eq!(
        words.first().map(String::as_str),
        Some(harness),
        "{role}: {words:?}"
    );
    let model_flag = if harness == "claude" { "--model" } else { "-m" };
    assert!(
        words.windows(2).any(|pair| pair == [model_flag, model]),
        "{role}: {words:?}"
    );
    let wanted = if harness == "claude" {
        effort.to_owned()
    } else {
        format!("model_reasoning_effort={effort}")
    };
    let effort_flag = if harness == "claude" {
        "--effort"
    } else {
        "-c"
    };
    assert!(
        words
            .windows(2)
            .any(|pair| pair[0] == effort_flag && pair[1] == wanted),
        "{role}: {words:?}"
    );
}

pub(super) fn assert_defaults(text: &str) {
    assert_role(text, "lead", "claude", "claude-opus-5-6", "high");
    let config = ae::config::parse_identity(text).expect("INI");
    assert!(!config.roster.iter().any(|(role, _)| role == "colead"));
    assert_eq!(config.workers, None);
    assert!(text.contains("layout = lead-solo\n"));
}

fn written(rig: &Rig, args: &[&str]) -> String {
    let (code, out, err) = rig.run(args);
    assert_eq!(code, Some(0), "{args:?}: {out}\n{err}");
    std::fs::read_to_string(&rig.config).expect("published config")
}

#[test]
fn discovered_pair_defaults_to_opus56_high_and_sol62_high() {
    let rig = Rig::new("roles-default", &["claude", "codex"]);
    assert_defaults(&written(&rig, &["init", "--yes"]));
    let pair = Rig::new("roles-default-pair", &["claude", "codex"]);
    let text = written(&pair, &["init", "--yes", "--colead-harness", "codex"]);
    assert_role(&text, "lead", "claude", "claude-opus-5-6", "high");
    assert_role(&text, "colead", "codex", "gpt-6.2-sol", "high");
}

#[test]
fn the_orchestrator_defaults_to_a_strong_model_at_medium_effort() {
    for (name, harnesses, harness, model) in [
        (
            "roles-orch-both",
            &["claude", "codex"][..],
            "codex",
            "gpt-6.3-astra",
        ),
        ("roles-orch-codex", &["codex"][..], "codex", "gpt-6.3-astra"),
        (
            "roles-orch-claude",
            &["claude"][..],
            "claude",
            "claude-fable-5-2",
        ),
    ] {
        let rig = Rig::new(name, harnesses);
        let text = written(&rig, &["init", "--yes"]);
        assert_role(&text, "orchestrator", harness, model, "medium");
        let words = command(&text, "orchestrator");
        // The codex seat keeps `-a never`; it does not take a lead's `--yolo`.
        assert!(!words.iter().any(|word| word == "--yolo"), "{words:?}");
        if harness == "codex" {
            assert!(words.windows(2).any(|p| p == ["-a", "never"]), "{words:?}");
        }
    }
}

#[test]
fn both_roles_select_all_three_fields_independently_and_can_swap_harnesses() {
    let rig = Rig::new("roles-swapped", &["claude", "codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-harness",
            "codex",
            "--lead-model",
            "gpt-6.1-sol",
            "--lead-effort",
            "low",
            "--colead-harness",
            "claude",
            "--colead-model",
            "claude-opus-5-6",
            "--colead-effort",
            "max",
        ],
    );
    assert_role(&text, "lead", "codex", "gpt-6.1-sol", "low");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "max");
}

#[test]
fn same_harness_roles_keep_different_efforts_without_overwriting_each_other() {
    let rig = Rig::new("roles-same", &["claude", "codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-harness",
            "claude",
            "--lead-model",
            "claude-opus-5-6",
            "--lead-effort",
            "medium",
            "--colead-harness",
            "claude",
            "--colead-model",
            "claude-opus-5-6",
            "--colead-effort",
            "xhigh",
        ],
    );
    assert_role(&text, "lead", "claude", "claude-opus-5-6", "medium");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "xhigh");
}

#[test]
fn selecting_a_nondefault_model_changes_only_the_requested_role() {
    let rig = Rig::new("roles-model", &["claude", "codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-model",
            "claude-sonnet-5-6",
            "--colead-harness",
            "codex",
        ],
    );
    assert_role(&text, "lead", "claude", "claude-sonnet-5-6", "high");
    assert_role(&text, "colead", "codex", "gpt-6.2-sol", "high");
}

#[test]
fn legacy_profile_flags_still_bind_the_requested_profiles() {
    let rig = Rig::new("roles-legacy", &["claude", "codex"]);
    let text = written(
        &rig,
        &["init", "--yes", "--lead", "opus56x", "--colead", "sol62x"],
    );
    let config = ae::config::parse_identity(&text).expect("INI");
    assert!(
        config
            .roster
            .contains(&("lead".to_owned(), "opus56x".to_owned()))
    );
    assert!(
        config
            .roster
            .contains(&("colead".to_owned(), "sol62x".to_owned()))
    );
    assert!(!command(&text, "lead").is_empty());
    assert!(!command(&text, "colead").is_empty());
}

#[test]
fn invalid_role_values_and_conflicting_flags_leave_no_config_or_proposal() {
    let cases: &[&[&str]] = &[
        &["--lead-harness", "missing"],
        &["--lead-harness", "grok"],
        &["--lead-model", "not-a-model"],
        &["--lead-harness", "claude", "--lead-model", "gpt-6.1-sol"],
        &["--lead-effort", "extreme"],
        &[
            "--colead-harness",
            "codex",
            "--colead-model",
            "claude-opus-5-6",
        ],
        &["--colead-model", "gpt-6-luna", "--colead-effort", "ultra"],
        &["--lead", "opus56x", "--lead-effort", "low"],
        &["--lead-effort", "low", "--lead", "opus56x"],
        &["--solo", "--colead-harness", "codex"],
        &["--colead-harness", "codex", "--solo"],
        &["--lead-effort", "low", "--lead-effort", "high"],
        &["--lead-model"],
        &["--lead-model", "bad\n[roster]"],
    ];
    for (index, flags) in cases.iter().enumerate() {
        let rig = Rig::new(&format!("roles-invalid-{index}"), &["claude", "codex"]);
        let mut args = vec!["init", "--yes"];
        args.extend_from_slice(flags);
        let (code, out, err) = rig.run(&args);
        assert_eq!(code, Some(2), "{args:?}: {out}\n{err}");
        assert!(err.contains("Usage: ae init"), "{err}");
        assert!(!rig.config.exists(), "{args:?}");
        assert!(!rig.config.with_file_name("config.proposed").exists());
    }
}

#[test]
fn partial_choices_infer_the_models_harness_and_keep_role_effort_defaults() {
    let rig = Rig::new("roles-infer", &["claude", "codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-model",
            "gpt-6.1-sol",
            "--colead-model",
            "claude-opus-5-6",
        ],
    );
    assert_role(&text, "lead", "codex", "gpt-6.1-sol", "high");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "high");
}

#[test]
fn codex_max_is_a_supported_effort_and_is_not_silently_replaced() {
    let rig = Rig::new("roles-max", &["codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-model",
            "gpt-6.1-sol",
            "--lead-effort",
            "max",
        ],
    );
    assert_role(&text, "lead", "codex", "gpt-6.1-sol", "max");
}

#[test]
fn claude_only_defaults_to_opus56_high_for_both_roles() {
    let rig = Rig::new("roles-claude", &["claude"]);
    let solo = written(&rig, &["init", "--yes"]);
    assert_role(&solo, "lead", "claude", "claude-opus-5-6", "high");
    assert!(!solo.contains("\ncolead = "));
    let pair = Rig::new("roles-claude-pair", &["claude"]);
    let text = written(&pair, &["init", "--yes", "--colead-effort", "high"]);
    assert_role(&text, "lead", "claude", "claude-opus-5-6", "high");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "high");
    assert!(!text.contains("\ncodex = codex\n"));
    assert!(!command(&text, "orchestrator").is_empty());
}

#[test]
fn codex_only_defaults_to_sol62_high_for_both_roles() {
    let rig = Rig::new("roles-codex", &["codex"]);
    let solo = written(&rig, &["init", "--yes"]);
    assert_role(&solo, "lead", "codex", "gpt-6.2-sol", "high");
    assert!(!solo.contains("\ncolead = "));
    let pair = Rig::new("roles-codex-pair", &["codex"]);
    let text = written(&pair, &["init", "--yes", "--colead-effort", "high"]);
    assert_role(&text, "lead", "codex", "gpt-6.2-sol", "high");
    assert_role(&text, "colead", "codex", "gpt-6.2-sol", "high");
    assert!(!text.contains("\nclaude = claude\n"));
    assert!(!command(&text, "orchestrator").is_empty());
}

pub(super) fn tmux(rig: &Rig, tail: &[&str]) -> String {
    let mut args = vec![
        "-f".to_owned(),
        "/dev/null".to_owned(),
        "-S".to_owned(),
        rig.scratch.join("tmux.sock").display().to_string(),
    ];
    args.extend(tail.iter().map(|word| (*word).to_owned()));
    let (ok, out) = super::super::phase2::run_tmux(&args, &rig.scratch);
    assert!(ok, "{args:?}: {out}");
    out
}

fn terminal(rig: &Rig, extra: &[&str]) {
    let mut tail = vec!["--no-orchestrator", "--palette", "a"];
    tail.extend_from_slice(extra);
    start_init(rig, &tail);
}

/// `ae init <tail>` on a real terminal, so every prompt the flags leave open is asked.
pub(super) fn start_init(rig: &Rig, tail: &[&str]) {
    let home = format!("HOME={}", rig.scratch.join("home").display());
    let state = format!("AE_HOME={}", rig.scratch.join("state").display());
    let config = format!("CONFIG_FILE={}", rig.config.display());
    let path = format!("PATH={}", rig.bin.display());
    let mut args = vec![
        // The pane must stay after `ae` exits, also when it exits at once, so the
        // option is set before the session exists, on this fixture's own server.
        "start-server",
        ";",
        "set-option",
        "-g",
        "remain-on-exit",
        "on",
        ";",
        "new-session",
        "-d",
        "-s",
        "ui",
        "-x",
        "180",
        "-y",
        "60",
        "/usr/bin/env",
        "-u",
        "TMUX",
        "-u",
        "TMUX_PANE",
        &home,
        &state,
        &config,
        &path,
        env!("CARGO_BIN_EXE_ae"),
        "init",
    ];
    args.extend_from_slice(tail);
    tmux(rig, &args);
}

pub(super) fn wait_prompt(rig: &Rig, needle: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let out = tmux(rig, &["capture-pane", "-p", "-t", "ui:0.0", "-S", "-200"]);
        if out.contains(needle) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "waiting for {needle}: {out}"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

pub(super) fn answer(rig: &Rig, prompt: &str, value: &str) {
    wait_prompt(rig, prompt);
    if !value.is_empty() {
        tmux(rig, &["send-keys", "-l", "-t", "ui:0.0", value]);
    }
    tmux(rig, &["send-keys", "-t", "ui:0.0", "Enter"]);
}

/// Let agents act without asking: what `ae init` wrote before it asked.
pub(super) fn agree(rig: &Rig) {
    answer(rig, "May agents run commands", "yes");
}

#[test]
fn terminal_chooses_each_roles_harness_model_and_effort_separately() {
    let rig = Rig::new("roles-terminal", &["claude", "codex"]);
    terminal(&rig, &[]);
    answer(&rig, "Lead harness", "codex");
    answer(&rig, "Lead model", "gpt-6.1-sol");
    answer(&rig, "Lead effort", "low");
    answer(&rig, "Colead harness", "claude");
    answer(&rig, "Colead model", "claude-opus-5-6");
    answer(&rig, "Colead effort", "max");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert_role(&text, "lead", "codex", "gpt-6.1-sol", "low");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "max");
}

#[test]
fn terminal_accepts_recomputed_model_defaults_after_harness_changes() {
    let rig = Rig::new("roles-terminal-default", &["claude", "codex"]);
    terminal(&rig, &[]);
    answer(&rig, "Lead harness", "codex");
    answer(&rig, "Lead model", "");
    answer(&rig, "Lead effort", "");
    answer(&rig, "Colead harness", "claude");
    answer(&rig, "Colead model", "");
    answer(&rig, "Colead effort", "");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert_role(&text, "lead", "codex", "gpt-6.2-sol", "high");
    assert_role(&text, "colead", "claude", "claude-opus-5-6", "high");
}

#[test]
fn terminal_can_choose_solo_and_skip_the_colead_model_and_effort() {
    let rig = Rig::new("roles-terminal-solo", &["claude", "codex"]);
    terminal(&rig, &["--lead", "opus56x"]);
    answer(&rig, "Colead harness", "solo");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    let config = ae::config::parse_identity(&text).expect("INI");
    assert!(!config.roster.iter().any(|(role, _)| role == "colead"));
    assert!(text.contains("layout = lead-solo\n"));
}

#[test]
fn role_choices_use_existing_proposal_and_force_backup_rules() {
    let rig = Rig::new("roles-proposal", &["claude", "codex"]);
    std::fs::create_dir_all(rig.config.parent().expect("config parent")).expect("parent");
    std::fs::write(&rig.config, b"original\n").expect("existing config");
    let args = [
        "init",
        "--yes",
        "--lead-effort",
        "low",
        "--colead-effort",
        "high",
    ];
    let (code, out, err) = rig.run(&args);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(std::fs::read(&rig.config).expect("original"), b"original\n");
    let proposed =
        std::fs::read_to_string(rig.config.with_file_name("config.proposed")).expect("proposal");
    assert_role(&proposed, "lead", "claude", "claude-opus-5-6", "low");
    assert_role(&proposed, "colead", "codex", "gpt-6.2-sol", "high");
    let mut forced = args.to_vec();
    forced.push("--force");
    let text = written(&rig, &forced);
    assert_role(&text, "lead", "claude", "claude-opus-5-6", "low");
    assert_role(&text, "colead", "codex", "gpt-6.2-sol", "high");
    let backups: Vec<_> = std::fs::read_dir(rig.config.parent().expect("parent"))
        .expect("files")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "bak"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).expect("backup"), b"original\n");
}

#[test]
fn explicit_ultra_flags_keep_their_existing_meaning() {
    let rig = Rig::new("roles-ultra", &["codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-model",
            "gpt-6.2-sol",
            "--lead-effort",
            "ultra",
            "--colead-model",
            "gpt-6.2-astra",
            "--colead-effort",
            "ultra",
        ],
    );
    assert_role(&text, "lead", "codex", "gpt-6.2-sol", "ultra");
    assert_role(&text, "colead", "codex", "gpt-6.2-astra", "ultra");
}

/// The models `ae init` offers, the same three times over, one list per harness.
const CLAUDE_OFFERS: [&str; 4] = [
    "claude-opus-5-6",
    "claude-fable-5-2",
    "claude-sonnet-5-6",
    "claude-haiku-5-5",
];
const CODEX_OFFERS: [&str; 4] = [
    "gpt-6.2-sol",
    "gpt-6.3-astra",
    "gpt-6.1-terra",
    "gpt-6-luna",
];

/// The last line of the pane that holds `label`, as printed.
fn prompt_line(rig: &Rig, label: &str) -> String {
    wait_prompt(rig, label);
    let out = tmux(
        rig,
        &["capture-pane", "-p", "-J", "-t", "ui:0.0", "-S", "-200"],
    );
    out.lines()
        .rev()
        .find(|line| line.contains(label))
        .unwrap_or_else(|| panic!("{label} not on screen: {out}"))
        .to_owned()
}

#[test]
fn every_role_prompt_offers_the_same_models_of_the_chosen_harness() {
    for (name, harness, offers) in [
        ("roles-offers-claude", "claude", CLAUDE_OFFERS),
        ("roles-offers-codex", "codex", CODEX_OFFERS),
    ] {
        let rig = Rig::new(name, &["claude", "codex"]);
        start_init(&rig, &["--palette", "a"]);
        let listed = format!("({})", offers.join(", "));
        for role in ["Lead", "Colead", "Orchestrator"] {
            answer(&rig, &format!("{role} harness"), harness);
            let line = prompt_line(&rig, &format!("{role} model ["));
            assert!(line.contains(&listed), "{role}: {line}");
            answer(&rig, &format!("{role} model"), "");
            if role == "Lead" {
                // The catalog row's words: codex also takes `ultra`, which the row omits.
                let line = prompt_line(&rig, "Lead effort [");
                assert!(line.contains("(low, medium, high, xhigh, max)"), "{line}");
            }
            answer(&rig, &format!("{role} effort"), "");
        }
        agree(&rig);
        wait_prompt(&rig, "Wrote config to");
    }
}

#[test]
fn the_orchestrator_is_asked_like_a_role_and_defaults_to_astra_at_medium() {
    let rig = Rig::new("roles-orch-ask", &["claude", "codex"]);
    start_init(&rig, &["--palette", "a"]);
    for prompt in [
        "Lead harness",
        "Lead model",
        "Lead effort",
        "Colead harness [solo]",
    ] {
        answer(&rig, prompt, "");
    }
    let asked = prompt_line(&rig, "Orchestrator harness [codex]");
    assert!(asked.contains("'none'"), "{asked}");
    answer(&rig, "Orchestrator harness", "");
    answer(&rig, "Orchestrator model [gpt-6.3-astra]", "");
    answer(&rig, "Orchestrator effort [medium]", "");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert!(
        text.contains("\norchestrator = astra63-medium-orch\n"),
        "{text}"
    );
    assert_eq!(
        command(&text, "orchestrator"),
        [
            "codex",
            "-m",
            "gpt-6.3-astra",
            "-c",
            "model_reasoning_effort=medium",
            "-a",
            "never"
        ]
    );
}

#[test]
fn a_claude_orchestrator_takes_fable_at_medium_without_the_codex_flags() {
    let rig = Rig::new("roles-orch-ask-claude", &["claude", "codex"]);
    start_init(
        &rig,
        &["--lead", "opus56x", "--colead", "sol62x", "--palette", "a"],
    );
    answer(&rig, "Orchestrator harness", "claude");
    answer(&rig, "Orchestrator model [claude-fable-5-2]", "");
    answer(&rig, "Orchestrator effort [medium]", "");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let text = std::fs::read_to_string(&rig.config).expect("interactive config");
    assert_eq!(
        command(&text, "orchestrator"),
        [
            "claude",
            "--permission-mode",
            "bypassPermissions",
            "--model",
            "claude-fable-5-2",
            "--effort",
            "medium"
        ]
    );
}

#[test]
fn the_orchestrator_prompt_takes_none_and_a_harness_without_a_model_list() {
    for (name, answered, wanted) in [
        ("roles-orch-none", "none", None),
        ("roles-orch-grok", "grok", Some("grok47h")),
    ] {
        let rig = Rig::new(name, &["claude", "codex", "grok"]);
        start_init(
            &rig,
            &["--lead", "opus56x", "--colead", "sol62x", "--palette", "a"],
        );
        answer(&rig, "Orchestrator harness", answered);
        agree(&rig);
        wait_prompt(&rig, "Wrote config to");
        let text = std::fs::read_to_string(&rig.config).expect("interactive config");
        let config = ae::config::parse_identity(&text).expect("INI");
        let bound = config
            .roster
            .iter()
            .find(|(role, _)| role == "orchestrator")
            .map(|(_, profile)| profile.as_str());
        assert_eq!(bound, wanted, "{text}");
    }
}

#[test]
fn legacy_model_ids_are_still_accepted_by_flag_and_when_typed() {
    let rig = Rig::new("roles-legacy-ids", &["claude", "codex"]);
    let text = written(
        &rig,
        &[
            "init",
            "--yes",
            "--lead-model",
            "fable",
            "--colead-model",
            "gpt-6-sol",
        ],
    );
    assert_role(&text, "lead", "claude", "fable", "high");
    assert_role(&text, "colead", "codex", "gpt-6-sol", "high");

    let typed = Rig::new("roles-legacy-typed", &["claude", "codex"]);
    terminal(&typed, &[]);
    answer(&typed, "Lead harness", "codex");
    answer(&typed, "Lead model", "gpt-6.2-astra");
    answer(&typed, "Lead effort", "");
    answer(&typed, "Colead harness", "claude");
    answer(&typed, "Colead model", "fable");
    answer(&typed, "Colead effort", "");
    agree(&typed);
    wait_prompt(&typed, "Wrote config to");
    let text = std::fs::read_to_string(&typed.config).expect("interactive config");
    assert_role(&text, "lead", "codex", "gpt-6.2-astra", "high");
    assert_role(&text, "colead", "claude", "fable", "high");
}

#[test]
fn the_palette_prompt_names_each_choice() {
    let rig = Rig::new("roles-palette-names", &["claude", "codex"]);
    start_init(
        &rig,
        &[
            "--lead",
            "opus56x",
            "--colead",
            "sol62x",
            "--no-orchestrator",
        ],
    );
    agree(&rig);
    let line = prompt_line(&rig, "Palette [darcula]");
    for name in ["darcula", "a = neutral dark", "b = warmer neutrals"] {
        assert!(line.contains(name), "{name}: {line}");
    }
    answer(&rig, "Palette", "");
    wait_prompt(&rig, "Wrote config to");
}

#[test]
fn discovery_names_the_sign_in_command_of_each_found_tool_only() {
    const SIGN_IN: [(&str, &str); 7] = [
        ("claude", "claude auth login"),
        ("codex", "codex login"),
        ("grok", "grok login"),
        ("agy", "agy login"),
        ("opencode", "opencode auth login"),
        ("gemini", "run `gemini` once"),
        ("muse", "muse login"),
    ];
    let every: Vec<&str> = SIGN_IN.iter().map(|(tool, _)| *tool).collect();
    for (name, tools) in [
        ("roles-signin-all", every.as_slice()),
        ("roles-signin-codex", &["codex"][..]),
    ] {
        let rig = Rig::new(name, tools);
        let (code, out, err) = rig.run(&["init", "--yes"]);
        assert_eq!(code, Some(0), "{out}\n{err}");
        for (tool, hint) in SIGN_IN {
            assert_eq!(out.contains(hint), tools.contains(&tool), "{tool}: {out}");
        }
    }
}
