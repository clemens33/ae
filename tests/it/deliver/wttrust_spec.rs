//! FROZEN ACCEPTANCE (slice wttrust): no helper types at the import question of Claude Code or at
//! the trust question of a repository, and each says what stands there.
//!
//! Escape answers the first question with `No` for the whole project, and Claude never asks again.
//! At the second one Escape ends Claude. So a key is lost work, also the Escape of an interrupt.
//!
//! The screens are real captures (READMEs of their folders). The real `ae` runs against the fake
//! screen, which keeps every byte it gets.

use ae::deliver;
use ae::tool::ToolKind;

use super::{HUMAN_REQUEST, Rig};

macro_rules! imports {
    ($name:literal) => {
        include_str!(concat!(
            "../../fixtures/claude-imports/claude-imports-",
            $name,
            ".txt"
        ))
    };
}

macro_rules! repository {
    ($name:literal) => {
        include_str!(concat!(
            "../../fixtures/claude-trust/claude-trust-repo-",
            $name,
            ".txt"
        ))
    };
}

const IMPORTS: &str = imports!("2.1.358-80x24");
const REPOSITORY: &str = repository!("worktree-2.1.358-80x24");
const CODEX: &str =
    include_str!("../../fixtures/codex-trust/codex-trust-worktree-0.180.0-80x24.txt");
const BODY: &str = "wttrust canary";

/// What a helper says at the import question: the question, its name and the two ways out.
const NAMED: [&str; 4] = [
    "Allow external CLAUDE.md file imports?",
    "Claude Code's question about CLAUDE.md imports",
    "answer it in the pane",
    "or start the worker in the root folder of the checkout",
];

/// Every helper that types into a pane. The first one is the interrupt without a message.
const HELPERS: [(&str, &[&str]); 6] = [
    (ae::cli::INTERRUPT, &["tui"]),
    (ae::cli::INTERRUPT, &["tui", BODY]),
    (ae::cli::SEND, &["tui", BODY]),
    (ae::cli::ASK, &["tui", BODY]),
    (ae::cli::REVIEW, &["tui", BODY]),
    (ae::cli::REPLY, &[HUMAN_REQUEST, BODY]),
];

/// `verb` types nothing, says every part of `said` and records that nothing arrived.
fn refused(rig: &Rig, case: &str, (verb, words): (&str, &[&str]), said: &[&str]) {
    let before = rig.events();
    let (code, stderr) = rig.run(verb, words, &[("AE_SEND_DEFER_SEC", "0")]);
    let wire = rig.wire();
    let typed = String::from_utf8_lossy(&wire);
    assert_eq!(typed, "", "{case}: no byte and no key: {stderr}");
    assert_eq!(code, Some(1), "{case}: refused: {stderr}");
    for part in said {
        assert!(stderr.contains(part), "{case}: {part:?} in {stderr}");
    }
    assert_eq!(rig.enter_count(), 0, "{case}: nothing was answered");
    rig.abandoned_since(&before);
}

/// Each of `helpers` meets `frame` in a pane of its own. The open request of the seat stays open.
fn each(tag: &str, (tool, frame): (&str, &str), helpers: &[(&str, &[&str])], said: &[&str]) {
    for (at, helper) in helpers.iter().enumerate() {
        let case = format!("{} with {} words", helper.0, helper.1.len());
        let rig = Rig::with_frame(&format!("{tag}-{at}"), tool, frame);
        rig.seed_human_request();
        refused(&rig, &case, *helper, said);
        let request = ae::reply::find(&rig.dir, HUMAN_REQUEST).map(|request| request.status);
        assert_eq!(request, Some(ae::requests::Status::Pending), "{case}");
    }
}

/// RED on `a620a86d2`: Escape. With a message ae also pastes it there and presses Enter three
/// times.
///
/// Kills: an Escape that answers `No` for the whole project.
#[test]
fn wttrust_an_interrupt_presses_no_escape_at_the_import_question() {
    each("wt-stop", ("claude", IMPORTS), &HELPERS[..2], &NAMED);
}

/// RED on `a620a86d2`: `target stayed busy (composer occupied …)`, and a person learns nothing.
///
/// Kills: a name that only the watchdog knows.
#[test]
fn wttrust_a_message_is_refused_with_the_name_of_the_import_question() {
    each("wt-imp", ("claude", IMPORTS), &HELPERS[2..], &NAMED);
}

/// RED on `a620a86d2`: Escape, which ends Claude here.
#[test]
fn wttrust_no_helper_types_at_the_question_about_a_repository() {
    let said = ["Trust this repository?", "human"];
    each("wt-repo", ("claude", REPOSITORY), &HELPERS, &said);
}

/// Control: ae names Codex's question in a worktree today, and types nothing there.
#[test]
fn wttrust_no_helper_types_at_the_codex_question_in_a_worktree() {
    let said = ["Trust this folder?", "human"];
    each("wt-codex", ("codex", CODEX), &HELPERS, &said);
}

/// What a spawn says about the pane it cannot use.
fn reason(rig: &Rig) -> String {
    deliver::pane_blocker(&rig.server(), &rig.pane, ToolKind::Claude)
        .map(|blocker| blocker.clause())
        .unwrap_or_default()
}

/// Both selections, and a pane of 39 columns where the rule above the title stands only in the
/// history. A send, an interrupt and the reason of a spawn all name the question there. The fake
/// drops the blank last row of a capture, so 22 rows show here what 23 rows show with Claude.
///
/// RED on `a620a86d2`: `target stayed busy (composer occupied …)`.
///
/// Kills: a name that needs the preselected `No` or the rule on the visible screen.
#[test]
fn wttrust_the_import_question_is_named_with_yes_and_in_a_narrow_pane() {
    let long = imports!("2.1.358-39x23.history");
    for (case, frame) in [("yes", imports!("yes-2.1.358-80x24")), ("narrow", long)] {
        let rig = Rig::with_frame(&format!("wt-at-{case}"), "claude", frame);
        if case == "narrow" {
            rig.tmux(&["resize-window", "-t", &rig.pane, "-x", "39", "-y", "22"]);
            rig.frame_barrier();
            let (_, seen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
            assert!(!seen.contains('─'), "setup: no rule in sight: {seen}");
        }
        refused(&rig, case, (ae::cli::SEND, &["tui", BODY]), &NAMED);
        refused(&rig, case, (ae::cli::INTERRUPT, &["tui"]), &NAMED);
        let reason = reason(&rig);
        for words in [NAMED[1], "root folder of the checkout"] {
            assert!(reason.contains(words), "{case}: {words:?} in {reason:?}");
        }
    }
}

/// Control: the same words above a live input box are a quote. A send arrives.
///
/// Kills: a name from the title or the options alone, which would stop every message to a seat that
/// talks about this question.
#[test]
fn wttrust_a_quoted_import_question_still_takes_a_send() {
    let idle = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
    let from = idle.find('─').unwrap_or_else(|| panic!("setup: a box"));
    let quoted = format!("{}\n\n{}", IMPORTS.trim_end(), &idle[from..]);
    let rig = Rig::with_frame("wt-quote", "claude", &quoted);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", BODY], &[("AE_SEND_DEFER_SEC", "0")]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(rig.submitted().ends_with(BODY), "the message arrived");
    assert_eq!(rig.enter_count(), 1, "one Enter");
}
