//! Acceptance: `ae init` explains each role before it asks, and says what it wrote.
//!
//! ORACLE: what a person needs on the first day. Without a word on `Colead` and `Orchestrator` the
//! questions are a guess, a config that exists already must be named before the answers and not
//! after them, and the end names the choices and the next command. The questions themselves stay as
//! `initroles_spec` pins them.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixture helpers require an owned scratch setup"
)]

use super::Rig;
use super::initroles_spec::{agree, answer, start_init, tmux, wait_prompt};

const LEAD: &str = "the agent you talk to";
const COLEAD: &str = "a second lead that shares the work";
const ORCHESTRATOR: &str = "coordinates your sessions";
const SEPARATE: &str = "It is a separate agent for all sessions and uses the same account. Choose none for a single agent.";
const STARTS: &str = "The orchestrator starts with your first session. ae list shows it, ae stop orchestrator stops it until you start ae again.";
const NEXT: &str = "Next, in your project folder: ae <name>";

/// The lines below the one that starts with `mark`.
fn below<'a>(said: &'a str, mark: &str) -> Vec<&'a str> {
    said.lines()
        .skip_while(|line| !line.starts_with(mark))
        .skip(1)
        .collect()
}

/// A config that a person wrote before.
fn existing(rig: &Rig) {
    std::fs::create_dir_all(rig.config.parent().expect("config parent")).expect("parent");
    std::fs::write(&rig.config, b"original\n").expect("existing config");
}

/// What the terminal shows, with wrapped rows joined.
fn screen(rig: &Rig) -> Vec<String> {
    tmux(
        rig,
        &["capture-pane", "-p", "-J", "-t", "ui:0.0", "-S", "-200"],
    )
    .lines()
    .map(|row| row.trim_end().to_owned())
    .collect()
}

/// Where the first row that holds `words` stands.
fn place(rows: &[String], words: &str) -> usize {
    rows.iter()
        .position(|row| row.contains(words))
        .unwrap_or_else(|| panic!("{words} not on screen: {rows:#?}"))
}

#[test]
fn a_written_config_names_each_choice_and_the_next_command() {
    let rig = Rig::new("summary-write", &["claude", "codex"]);
    let (code, out, err) = rig.run(&["init", "--yes"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        below(&out, "Wrote config to "),
        [
            format!("Lead: opus56-high ({LEAD})"),
            format!("Colead: none ({COLEAD})"),
            format!("Orchestrator: astra63-medium-orch ({ORCHESTRATOR})"),
            "Palette: darcula".to_owned(),
            STARTS.to_owned(),
            NEXT.to_owned(),
        ],
        "{out}"
    );
    assert!(err.is_empty(), "{err}");
}

#[test]
fn a_replaced_config_names_a_chosen_colead_and_a_missing_orchestrator() {
    let rig = Rig::new("summary-force", &["claude", "codex"]);
    existing(&rig);
    let (code, out, err) = rig.run(&[
        "init",
        "--yes",
        "--force",
        "--colead-harness",
        "codex",
        "--no-orchestrator",
        "--palette",
        "b",
    ]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        below(&out, "Replaced config at "),
        [
            format!("Lead: opus56-high ({LEAD})"),
            format!("Colead: sol62-high ({COLEAD})"),
            format!("Orchestrator: none ({ORCHESTRATOR})"),
            "Palette: b".to_owned(),
            NEXT.to_owned(),
        ],
        "{out}"
    );
}

/// CONTROL: a preview and a proposal chose nothing for good yet, so their output stays.
#[test]
fn a_preview_and_a_proposal_name_no_result() {
    let rig = Rig::new("summary-none", &["claude", "codex"]);
    let (code, preview, err) = rig.run(&["init"]);
    assert_eq!(code, Some(1), "{preview}\n{err}");
    existing(&rig);
    let (code, proposal, err) = rig.run(&["init", "--yes"]);
    assert_eq!(code, Some(0), "{proposal}\n{err}");
    for said in [&preview, &proposal] {
        for new in ["Lead: ", "Config exists: ", STARTS, NEXT] {
            assert!(!said.contains(new), "{new}: {said}");
        }
    }
    assert_eq!(
        proposal.lines().next_back().unwrap_or_default(),
        format!(
            "Review {}.proposed, then move it into place, or rerun with --force.",
            rig.config.display()
        )
    );
}

#[test]
fn each_role_is_explained_above_its_first_question() {
    let rig = Rig::new("summary-roles", &["claude", "codex"]);
    start_init(&rig, &["--palette", "a"]);
    for question in [
        "Lead harness",
        "Lead model",
        "Lead effort",
        "Colead harness",
        "Orchestrator harness",
        "Orchestrator model",
        "Orchestrator effort",
    ] {
        answer(&rig, question, "");
    }
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let rows = screen(&rig);
    for (role, words) in [
        ("Lead", LEAD),
        ("Colead", COLEAD),
        ("Orchestrator", ORCHESTRATOR),
    ] {
        let explained = format!("{role}: {words}");
        let mut asked = place(&rows, &format!("{role} harness ["));
        if role == "Orchestrator" {
            asked -= 1;
            assert_eq!(rows[asked], SEPARATE, "{rows:#?}");
        }
        assert_eq!(rows[..asked].last(), Some(&explained), "{rows:#?}");
        let told = rows.iter().filter(|row| **row == explained).count();
        assert_eq!(told, 1, "{role} is explained once: {rows:#?}");
    }
    assert!(
        !rows.iter().any(|row| row.contains("Config exists")),
        "there was no config: {rows:#?}"
    );
}

/// A flag settles a step or the whole role. The words stand above the first question that is left,
/// and a role without a question gets none.
#[test]
fn a_role_that_flags_settle_is_not_explained() {
    let rig = Rig::new("summary-flags", &["claude", "codex"]);
    start_init(
        &rig,
        &[
            "--lead",
            "opus56x",
            "--colead-harness",
            "codex",
            "--no-orchestrator",
            "--palette",
            "a",
        ],
    );
    answer(&rig, "Colead model", "");
    answer(&rig, "Colead effort", "");
    agree(&rig);
    wait_prompt(&rig, "Wrote config to");
    let rows = screen(&rig);
    let asked = place(&rows, "Colead model [");
    assert_eq!(
        rows[..asked].last(),
        Some(&format!("Colead: {COLEAD}")),
        "{rows:#?}"
    );
    for quiet in [
        format!("Lead: {LEAD}"),
        format!("Orchestrator: {ORCHESTRATOR}"),
        SEPARATE.to_owned(),
        STARTS.to_owned(),
    ] {
        assert!(!rows.contains(&quiet), "{quiet}: {rows:#?}");
    }
}

#[test]
fn an_existing_config_is_named_before_the_first_question() {
    for (name, force) in [
        ("summary-exists", None),
        ("summary-exists-force", Some("--force")),
    ] {
        let rig = Rig::new(name, &["claude", "codex"]);
        existing(&rig);
        let fate = if force.is_some() {
            "Your answers replace it; a backup stays beside it.".to_owned()
        } else {
            format!(
                "It stays as it is; the proposal goes to {}.proposed",
                rig.config.display()
            )
        };
        let mut tail = vec!["--colead", "sol62x", "--no-orchestrator", "--palette", "a"];
        tail.extend(force);
        start_init(&rig, &tail);
        wait_prompt(&rig, "Lead harness [");
        let rows = screen(&rig);
        let line = format!("Config exists: {}. {fate}", rig.config.display());
        let named = rows.iter().position(|row| *row == line);
        assert!(
            named.is_some_and(|at| at < place(&rows, "Lead harness [")),
            "{line}\n{rows:#?}"
        );
    }
}
