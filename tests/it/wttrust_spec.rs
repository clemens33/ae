//! FROZEN ACCEPTANCE (slice wttrust): what ae reads when the folder question comes from a worktree
//! of a worker, and when Claude Code asks about CLAUDE.md imports.
//!
//! In a linked worktree Codex 0.180.0 and Claude Code 2.1.358 draw TWO folders: the one the tool
//! stands in, and the main checkout that a "yes" trusts. ae reads such a question only when each
//! folder stands whole on one row of the measured block. Whether the two belong to the worker and
//! to its session needs Git and a live pane: `wttrust_live_spec.rs` pins that proof.
//!
//! Every frame is a real capture (see the README of its folder). The expected folders are the ones
//! that were made for the capture. This module is pure: no tmux, no process, no journal.

use ae::tmux::Key;
use ae::watchdog::{DialogKind, HumanPrompt, TrustSighting, human_prompt_class};

macro_rules! codex {
    ($name:literal) => {
        include_str!(concat!(
            "../fixtures/codex-trust/codex-trust-",
            $name,
            ".txt"
        ))
    };
}

macro_rules! claude {
    ($name:literal) => {
        include_str!(concat!(
            "../fixtures/claude-trust/claude-trust-repo-",
            $name,
            ".txt"
        ))
    };
}

macro_rules! imports {
    ($name:literal) => {
        include_str!(concat!(
            "../fixtures/claude-imports/claude-imports-",
            $name,
            ".txt"
        ))
    };
}

/// The folder of the worker in each frame. The main checkout is `/private/tmp/wttrust/proj`.
const WORKER: &str = "/private/tmp/wttrust/proj-wt/bob";
const NARROW: &str = "the pane is too narrow for the folder path, widen it";

const CODEX_80: &str = codex!("worktree-0.180.0-80x24");
const CODEX_LOW: &str = codex!("worktree-0.180.0-80x17");
const CODEX: [(&str, &str); 5] = [
    ("39x23", codex!("worktree-0.180.0-39x23")),
    ("80x24", CODEX_80),
    ("120x40", codex!("worktree-0.180.0-120x40")),
    ("160x50", codex!("worktree-0.180.0-160x50")),
    ("200x50", codex!("worktree-0.180.0-200x50")),
];

const CLAUDE_80: &str = claude!("worktree-2.1.358-80x24");
const CLAUDE_YES: &str = claude!("worktree-yes-2.1.358-80x24");
/// The paragraph fits into this pane, but `Opened from` and the long folder do not fit into one row.
const CLAUDE_APART: &str = claude!("worktree-apart-yes-2.1.358-95x40");
const CLAUDE_LOW: &str = claude!("worktree-2.1.358-120x12");
const CLAUDE_LOWEST: &str = claude!("worktree-2.1.358-120x10");
/// At 39 and 40 columns `Opened from` stands alone on its row and the whole folder follows.
const CLAUDE: [(&str, &str); 7] = [
    ("39x23", claude!("worktree-2.1.358-39x23")),
    ("40x40", claude!("worktree-2.1.358-40x40")),
    ("48x40", claude!("worktree-2.1.358-48x40")),
    ("80x24", CLAUDE_80),
    ("120x40", claude!("worktree-2.1.358-120x40")),
    ("160x50", claude!("worktree-2.1.358-160x50")),
    ("200x50", claude!("worktree-2.1.358-200x50")),
];

const IMPORTS_80: &str = imports!("2.1.358-80x24");
/// At 39 columns the rule above the title is one row higher than the pane, so the watchdog's look
/// into the history is the one that sees the whole question.
const IMPORTS: [(&str, &str); 6] = [
    ("39x23 with its history", imports!("2.1.358-39x23.history")),
    ("two files at 39x40", imports!("two-2.1.358-39x40")),
    ("80x24", IMPORTS_80),
    ("yes selected", imports!("yes-2.1.358-80x24")),
    ("120x40", imports!("2.1.358-120x40")),
    ("160x50", imports!("2.1.358-160x50")),
];

/// `frame` with its one `from` replaced, so that no case tests an unchanged frame.
fn swap(frame: &str, from: &str, to: &str) -> String {
    assert_eq!(frame.matches(from).count(), 1, "setup: one {from:?}");
    frame.replacen(from, to, 1)
}

/// `frame` has its name as the folder question of `bin`.
fn asked(case: &str, frame: &str, bin: &str) -> HumanPrompt {
    let question = match bin {
        "codex" => "Trust this folder?",
        _ => "Trust this repository?",
    };
    let prompt = human_prompt_class(frame, bin)
        .unwrap_or_else(|| panic!("{bin} {case}: the question has a name:\n{frame}"));
    assert_eq!(prompt.kind, DialogKind::FolderTrust, "{bin} {case}");
    assert_eq!(prompt.question, question, "{bin} {case}");
    assert!(!prompt.dismiss, "{bin} {case}: ae closes no question");
    prompt
}

/// `frame` is the whole measured question.
fn sighting(case: &str, frame: &str, bin: &str) -> TrustSighting {
    let prompt = asked(case, frame, bin);
    assert_eq!(prompt.differs, None, "{bin} {case}");
    prompt
        .trust
        .unwrap_or_else(|| panic!("{bin} {case}: the measured block is read"))
}

fn answerable(frame: &str, bin: &str) -> Option<TrustSighting> {
    human_prompt_class(frame, bin).and_then(|prompt| prompt.trust)
}

/// RED on `a620a86d2`: Codex's question is `dialog differs from the measured one (codex 0.180.0):
/// the folder row is not one row under "Folder access"`, and Claude's question has no name.
///
/// Kills: the main checkout read as the folder of the worker, a window that is one row too small at
/// 39 columns, `Opened from` that has to stand beside its folder, and one that may stand alone only
/// where the paragraph has two rows.
#[test]
fn wttrust_the_question_names_the_folder_of_the_worker_at_every_measured_size() {
    for (bin, frames, toward_yes) in [
        ("codex", &CODEX[..], None),
        ("claude", &CLAUDE[..], Some(Key::Down)),
    ] {
        for (size, frame) in frames {
            let read = sighting(size, frame, bin);
            assert_eq!(read.folder, WORKER, "{bin} {size}");
            assert_eq!(read.wrapped, None, "{bin} {size}: one whole row");
            assert_eq!(read.toward_yes, toward_yes, "{bin} {size}");
        }
    }
    let read = sighting("yes selected", CLAUDE_YES, "claude");
    assert_eq!((read.folder.as_str(), read.toward_yes), (WORKER, None));
    let long = "/private/tmp/wttrust/a-long-project-name-for-the-other-layout-of-the-rows-wt/bob";
    let read = sighting("a long folder", CLAUDE_APART, "claude");
    assert_eq!((read.folder.as_str(), read.toward_yes), (long, None));
}

/// The watchdog reads a pane with `capture-pane -J`. That keeps the blanks which Codex draws behind
/// its words: one on a blank row, and as many as fit behind a folder. The frames here have none.
///
/// RED on `a620a86d2`: the question is not read, with or without the blanks.
///
/// Kills: a reading that takes the blanks into the folder, or that knows a blank row only as empty.
#[test]
fn wttrust_the_blanks_behind_a_row_change_nothing() {
    for (size, frame) in CODEX {
        let wide: Option<usize> = size.split_once('x').and_then(|(wide, _)| wide.parse().ok());
        let Some(wide) = wide else {
            panic!("setup: the width in {size}");
        };
        let filled = frame.lines().map(|row| format!("{row:<wide$}"));
        let filled = filled.collect::<Vec<_>>().join("\n");
        let read = sighting(size, &filled, "codex");
        assert_eq!(read.folder, WORKER, "{size}");
        assert_eq!(read.wrapped, None, "{size}: one whole row");
    }
}

/// The answer compares its readings of the screen with each other. A change of the main checkout
/// alone has to show there, because that is the folder a "yes" trusts.
///
/// RED on `a620a86d2`: neither question is read.
#[test]
fn wttrust_another_main_checkout_is_another_reading() {
    for (bin, frame) in [("codex", CODEX_80), ("claude", CLAUDE_80)] {
        let other = swap(frame, "/wttrust/proj\n", "/wttrust/else\n");
        let [here, there] = [frame, other.as_str()].map(|frame| sighting("80x24", frame, bin));
        assert_eq!(here.folder, there.folder, "{bin}: the same worker");
        assert_ne!(here, there, "{bin}: another checkout");
    }
}

/// Codex and Claude cut a long folder at the edge, and a space at the cut leaves no trace.
///
/// RED on `a620a86d2`: Codex's words blame the version, and Claude's question has no name.
///
/// Kills: two rows joined into a folder that an answer rests on.
#[test]
fn wttrust_a_folder_on_two_rows_says_that_the_pane_is_too_narrow() {
    for (bin, case, frame) in [
        ("codex", "both", codex!("worktree-longpaths-0.180.0-39x40")),
        (
            "codex",
            "the worker's",
            codex!("worktree-longpath-0.180.0-39x40"),
        ),
        (
            "claude",
            "both",
            claude!("worktree-longpaths-2.1.358-39x40"),
        ),
        (
            "claude",
            "the worker's",
            claude!("worktree-longpath-2.1.358-39x40"),
        ),
    ] {
        let prompt = asked(case, frame, bin);
        assert_eq!(prompt.trust, None, "{bin} {case}: no answer");
        assert_eq!(prompt.differs.as_deref(), Some(NARROW), "{bin} {case}");
    }
}

/// A low pane drops the blank rows, and Claude then draws one more row under its hint.
///
/// RED on `a620a86d2` for Claude, whose question has no name. Codex is a control.
///
/// Kills: a reading that needs no blank rows, or that takes any row under the hint.
#[test]
fn wttrust_a_low_pane_is_named_and_gets_no_answer() {
    for (bin, case, frame) in [
        ("codex", "80x17", CODEX_LOW),
        ("claude", "120x12", CLAUDE_LOW),
        ("claude", "120x10", CLAUDE_LOWEST),
    ] {
        assert_eq!(asked(case, frame, bin).trust, None, "{bin} {case}");
    }
}

/// Control: one changed row, and nothing is answered. Each case starts from the frame that the
/// first test reads.
///
/// Kills: a note, a second folder or a blank row that is searched for and not compared.
#[test]
fn wttrust_one_changed_row_of_the_codex_question_gets_no_answer() {
    let note = "  Note: You’re in a subdirectory of a Git project. Trusting will apply to the\n  \
                repository root:\n";
    for (case, from, to) in [
        ("no heading", "  Folder access\n", "\n"),
        ("no note", note, ""),
        ("another note", "of a Git project", "of a Git worktree"),
        ("another reach", "repository root:", "folder above:"),
        ("a blank row in the note", "root:\n", "root:\n\n"),
        ("no blank row above the note", "/bob\n\n", "/bob\n"),
        ("no blank row above the question", "/proj\n\n", "/proj\n"),
        ("no second folder", "  /private/tmp/wttrust/proj\n", ""),
        ("a third folder", "/proj\n", "/proj\n  /private/tmp/more\n"),
        (
            "no absolute checkout",
            "  /private/tmp/wttrust/proj\n",
            "  proj\n",
        ),
        (
            "no absolute worktree",
            "  /private/tmp/wttrust/proj-wt/",
            "  ",
        ),
        ("another paragraph", "will be saved.", "will be kept."),
        ("another option", "1. Trust and continue", "1. Trust it all"),
        ("another hint", "esc back", "esc stay"),
    ] {
        let frame = swap(CODEX_80, from, to);
        assert_eq!(answerable(&frame, "codex"), None, "{case}:\n{frame}");
    }
}

/// Control for Claude, whose question today has no name and no answer.
#[test]
fn wttrust_one_changed_row_of_the_claude_question_gets_no_answer() {
    let rule = "─".repeat(80);
    let folders = " /private/tmp/wttrust/proj\n Opened from /private/tmp/wttrust/proj-wt/bob\n";
    let turned = " Opened from /private/tmp/wttrust/proj-wt/bob\n /private/tmp/wttrust/proj\n";
    for (case, from, to) in [
        ("no rule", rule.as_str(), ""),
        (
            "no blank row under the question",
            "repository?\n\n",
            "repository?\n",
        ),
        ("no blank row under the folders", "/bob\n\n", "/bob\n"),
        ("the folders turned", folders, turned),
        ("a blank row between the folders", "/proj\n", "/proj\n\n"),
        (
            "another row between the folders",
            "/proj\n",
            "/proj\n Run all\n",
        ),
        ("other words for the worktree", "Opened from", "Opened in"),
        (
            "two worktrees",
            "/bob\n",
            "/bob\n Opened from /private/tmp/more\n",
        ),
        (
            "a bar before one folder",
            " /private/tmp/wttrust/proj\n",
            " │ /private/tmp/wttrust/proj\n",
        ),
        (
            "no absolute checkout",
            " /private/tmp/wttrust/proj\n",
            " proj\n",
        ),
        (
            "no absolute worktree",
            "from /private/tmp/wttrust/proj-wt/",
            "from ",
        ),
        ("another paragraph", "without asking", "after asking"),
        (
            "another option",
            "I trust this repository",
            "I trust all of it",
        ),
        ("another hint", "esc to cancel", "esc to stay"),
        (
            "the question about a folder",
            "this repository?",
            "this folder?",
        ),
    ] {
        let frame = swap(CLAUDE_80, from, to);
        assert_eq!(answerable(&frame, "claude"), None, "{case}:\n{frame}");
    }
}

/// Control: the question without the note keeps its window of 20 rows. The frame is the capture at
/// 39 columns with the paragraph broken into more rows.
///
/// Kills: a window that grows for every question of Codex.
#[test]
fn wttrust_the_codex_question_without_a_note_keeps_its_window() {
    let short = codex!("modal-0.180.0-39x23");
    let breaks = [
        "edit, and",
        "your permission",
        "can run",
        "even without",
        "these files",
    ];
    let taller = |rows: usize| {
        breaks[..rows]
            .iter()
            .fold(short.to_owned(), |frame, words| {
                swap(&frame, words, &words.replacen(' ', "\n  ", 1))
            })
    };
    for (more, rows, read) in [(4, 20, true), (5, 21, false)] {
        let frame = taller(more);
        assert_eq!(frame.trim().lines().count(), rows, "setup: heading to hint");
        assert_eq!(answerable(&frame, "codex").is_some(), read, "{rows} rows");
    }
}

/// Every size, both selections and two files: one name, no answer of ae, and the way out.
///
/// RED on `a620a86d2`: the question has no name.
///
/// Kills: a name that depends on the selection, on the number of files or on one row for the title.
#[test]
fn wttrust_the_import_question_has_a_name_and_a_way_out() {
    for (size, frame) in IMPORTS {
        let prompt = human_prompt_class(frame, "claude")
            .unwrap_or_else(|| panic!("{size}: the question has a name:\n{frame}"));
        assert_eq!(
            prompt.question, "Allow external CLAUDE.md file imports?",
            "{size}"
        );
        assert_eq!(
            prompt.kind.label(),
            "Claude Code's question about CLAUDE.md imports",
            "{size}"
        );
        let way_out = prompt.kind.action();
        assert!(
            way_out.contains("answer it in the pane")
                && way_out.contains("or start the worker in the root folder of the checkout"),
            "{size}: {way_out}"
        );
        assert!(
            prompt.keys.contains("enter to confirm") && prompt.keys.contains("esc to disable"),
            "{size}: {}",
            prompt.keys
        );
        assert_eq!((prompt.trust, prompt.dismiss), (None, false), "{size}");
    }
}

/// Control: a question that stands as text above a live input box is no question.
///
/// Kills: a name from the title or from the options alone.
#[test]
fn wttrust_a_quoted_question_is_none() {
    let codex = include_str!("../fixtures/harness-state/codex-idle-hint-0.159.2.txt");
    let claude = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    let from = claude.find('─').unwrap_or_else(|| panic!("setup: a box"));
    for (bin, frame, live) in [
        ("codex", CODEX_80, codex),
        ("claude", CLAUDE_80, &claude[from..]),
        ("claude", IMPORTS_80, &claude[from..]),
    ] {
        assert!(live.trim_end().lines().count() < 8, "setup: the box alone");
        assert_eq!(human_prompt_class(live, bin), None, "setup: {live}");
        let quoted = format!("{}\n\n{live}", frame.trim_end());
        assert_eq!(human_prompt_class(&quoted, bin), None, "{bin}:\n{quoted}");
    }
}

/// Control: each question belongs to its own tool.
#[test]
fn wttrust_no_other_tool_reads_these_questions() {
    for (owner, frames) in [
        ("codex", &CODEX[..]),
        ("claude", &CLAUDE[..]),
        ("claude", &IMPORTS[..]),
    ] {
        let bins = ["claude", "codex", "agy", "muse", "grok", "opencode"];
        for bin in bins.into_iter().filter(|bin| *bin != owner) {
            for (size, frame) in frames {
                assert_eq!(human_prompt_class(frame, bin), None, "{size} as {bin}");
            }
        }
    }
}

/// Pane text is hostile. A cut frame is read without a panic, and only the whole block is answered:
/// from the row under the first blank one to the hint.
#[test]
fn wttrust_no_cut_of_a_question_is_answered() {
    for (bin, frames) in [
        ("codex", &CODEX[..]),
        ("claude", &CLAUDE[..]),
        ("claude", &IMPORTS[..]),
    ] {
        for (size, frame) in frames {
            let rows: Vec<&str> = frame.trim_end().lines().collect();
            for from in 0..rows.len() {
                for to in from..=rows.len() {
                    if let Some(read) = answerable(&rows[from..to].join("\n"), bin) {
                        assert_eq!(read.folder, WORKER, "{bin} {size}: rows {from}..{to}");
                        let whole = from <= 1 && to == rows.len();
                        assert!(whole, "{bin} {size}: rows {from}..{to} are no whole block");
                    }
                }
            }
        }
    }
}
