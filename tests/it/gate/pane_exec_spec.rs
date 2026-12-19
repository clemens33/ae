//! Frozen paneexec acceptance (design section 6, items 1 to 13).
//!
//! Base `b5f9a304ad2d975507170b9d6c481b659f1727fc`. The driver installs this
//! file byte-identically and writes `super::pane_exec` (`tests/it/gate/pane_exec.rs`).
//! This file is the oracle. A defect comes back to the author with evidence.
//!
//! `pane_exec::scan` is pure: the caller hands in `(path, text)` files and the
//! allow-list. It reads no filesystem and no environment. A file that is not a
//! `proc_macro2` token stream panics with that path and the lex error. Line
//! numbers are 1-based against the handed-in text, with no trim.
//!
//! ```text
//! pub(crate) struct Start {
//!     pub(crate) path: String,
//!     pub(crate) line: usize,
//!     pub(crate) class: Class,
//!     pub(crate) verb: String,
//!     pub(crate) command: String,
//! }
//! pub(crate) enum Class { Violation, Argv, NoCommand, Safe, Unresolved }
//! pub(crate) struct Outcome {
//!     pub(crate) starts: Vec<Start>,
//!     pub(crate) violations: Vec<Start>,
//!     pub(crate) stale: Vec<(String, String, String)>,
//! }
//! pub(crate) fn scan(files: &[(&str, &str)], exempt: &[(&str, &str, &str)]) -> Outcome;
//! pub(crate) const EXEC_EXEMPT: &[(&str, &str, &str)];
//! ```
//!
//! `Class`, `Start` and `Outcome` derive `Copy` (class only), `Clone`, `Debug`,
//! `PartialEq` and `Eq`. `starts` is every pane start, in caller file order and
//! then source order. `violations` is the unsuppressed `Class::Violation` starts
//! in that same order (owned copies, class still `Violation`). `stale` is the
//! exempt rows that matched no violation, in exempt-slice order, as owned
//! `(path, command, reason)`.
//!
//! A pane start is one of these, and a rule-1 group is not scanned again:
//!
//! 1. A `[...]` group whose first element is a string literal exactly equal to a
//!    verb. Its elements are the argv. Walk every group, including groups inside
//!    `assert!` and `vec!`. Do not fold `concat!` or adjacent literals.
//! 2. A string literal whose first whitespace-separated word is exactly a verb
//!    and which has at least one further word, unless that literal is an element
//!    of a group already emitted by rule 1. Split the literal on ASCII
//!    whitespace from the verb on. When the literal's parent group is `(...)`
//!    and the next argument is a `[...]` group, with an optional `&` before it,
//!    append that group's elements whole (do not split them on spaces). A parent
//!    `[...]` does not append sibling elements. String contents are command
//!    text, never Rust: do not lex inside a literal.
//!
//! Verbs: `new-session`, `new-window`, `split-window`, `respawn-pane`,
//! `respawn-window`.
//!
//! Flags are words before the first positional. A word that starts with `-` is a
//! flag. These flags consume the next element; every other `-word` is boolean:
//!
//! * `new-session`: `-c -e -f -F -n -s -t -x -y`
//! * `new-window`: `-c -e -F -n -t`
//! * `split-window`: `-c -e -F -l -p -t`
//! * `respawn-pane` and `respawn-window`: `-c -e -t`
//!
//! Two or more positionals: `Class::Argv`, `command` empty. Zero positionals:
//! `Class::NoCommand`, `command` empty. Exactly one positional:
//!
//! * A string literal supplies its exact contents (escapes decoded).
//! * `&name`, `name` or `name.as_str()` resolves to the nearest preceding
//!   `let` binding of that name in the same file. `let mut` is the same form.
//!   The binding is `let NAME = "..."` or `let NAME = format!("...", ...)`.
//!   Tokens may have whitespace between them. The format text is the first
//!   literal unchanged, so `format!("sleep {}", n)` is `sleep {}`. A `{...}`
//!   placeholder stays in the text, counts as one word and is not a
//!   metacharacter. A nearer `let NAME = <other>` makes the use unresolved;
//!   do not skip it. A type ascription is not a recognised form.
//! * Anything else is `Class::Unresolved`. `command` is the element's tokens
//!   concatenated with no added whitespace (`&helper()`, `&command`). An
//!   unresolved start is listed and is never a violation.
//!
//! The one positional's text is a `Class::Violation` unless it is `Class::Safe`.
//! Safe when the exact text contains `;`, `&`, `|`, `(`, `)`, `<`, `>`, a
//! backtick, or a newline (`\n` or `\r`), or its first character is `!`, or it
//! has no words, or the words after leading assignments start with `exec`, or
//! that first word is a bare shell.
//! The stored `command` is always the exact text. An assignment word contains
//! `=` and the part before the first `=` is `[A-Za-z_][A-Za-z0-9_]*`. A bare
//! shell is `sh`, `bash`, `dash`, `zsh` or `fish`, with an optional `/bin/` or
//! `/usr/bin/` prefix, and every later word starts with `-`. The word `exec` is
//! exact and must be the first word after the assignments.
//!
//! An exempt row is `(path, command, reason)`. It suppresses every violation
//! with that exact path and exact command. A row that suppresses none is stale.
//! A `Safe` start does not consume a row. `EXEC_EXEMPT` is exactly
//! `src/l2_model/session_tmux.rs` / `/m/watchdog` and the same path /
//! `/m/events-tail`, each with a non-empty reason, in that order.

use super::pane_exec::{self, Class, Outcome, Start};

const PATH: &str = "tests/it/x.rs";
const SESSION_TMUX: &str = "src/l2_model/session_tmux.rs";
const FAILURE: &str = "\
these pane commands reach tmux as ONE string, so the server's default shell runs them with `sh -c`. \
macOS /bin/sh (bash) execs a single simple command; Linux /bin/sh (dash) forks it and stays the pane's \
foreground process, so ae counts the pane as a shell on Linux only (orphanask, v2026.12.84 stage 1). \
Start each with `exec ` (after any `NAME=value`), or pass the command as separate argv words, or add \
(path, command, reason) to EXEC_EXEMPT:";

fn line_of(body: &str, needle: &str) -> usize {
    body.lines()
        .position(|line| line.contains(needle))
        .expect("the fixture contains the needle")
        + 1
}

fn scan_body(body: &str) -> Outcome {
    let outcome = pane_exec::scan(&[(PATH, body)], &[]);
    assert!(outcome.stale.is_empty(), "no exempt row was offered");
    assert_eq!(
        violation_rows(&outcome.starts),
        violation_rows(&outcome.violations)
    );
    for start in &outcome.starts {
        assert_eq!(start.path, PATH);
        assert!(start.line >= 1, "lines are 1-based");
        assert!(!start.verb.is_empty(), "a pane start names its verb");
    }
    outcome
}

fn violation_rows(starts: &[Start]) -> Vec<(usize, String, String)> {
    starts
        .iter()
        .filter(|start| start.class == Class::Violation)
        .map(|start| (start.line, start.verb.clone(), start.command.clone()))
        .collect()
}

fn rows(outcome: &Outcome) -> Vec<(Class, String, String)> {
    outcome
        .starts
        .iter()
        .map(|start| (start.class, start.verb.clone(), start.command.clone()))
        .collect()
}

fn expect_rows(outcome: &Outcome, expect: &[(Class, &str, &str)]) {
    let got = rows(outcome);
    let want: Vec<(Class, String, String)> = expect
        .iter()
        .map(|(class, verb, command)| (*class, (*verb).to_owned(), (*command).to_owned()))
        .collect();
    assert_eq!(got, want);
}

fn only(outcome: &Outcome) -> &Start {
    assert_eq!(outcome.starts.len(), 1, "{:?}", outcome.starts);
    &outcome.starts[0]
}

fn class_name(class: Class) -> &'static str {
    match class {
        Class::Violation => "violation",
        Class::Argv => "argv",
        Class::NoCommand => "no-command",
        Class::Safe => "safe",
        Class::Unresolved => "unresolved",
    }
}

fn site_line(start: &Start) -> String {
    let command = start
        .command
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('"', "\\\"");
    format!(
        "`{}:{}: {} \"{command}\"`",
        start.path, start.line, start.verb
    )
}

/// Section 6 item 1. The reported line is the verb literal, not the command.
#[test]
fn a_one_string_command_in_a_slice_is_a_violation() {
    let body = r#"fn f() {
    rig.tmux(&[
        "new-session",
        "-d",
        "-s",
        "x",
        "sleep 600",
    ]);
}
"#;
    let outcome = scan_body(body);
    let start = only(&outcome);
    assert_eq!(start.class, Class::Violation);
    assert_eq!(start.verb, "new-session");
    assert_eq!(start.command, "sleep 600");
    assert_eq!(start.line, line_of(body, "\"new-session\""));
    assert_ne!(start.line, line_of(body, "\"sleep 600\""));
}

/// Section 6 item 2. A split line is argv. A verb that is not the first word is not a start.
/// Text inside a string literal is not scanned again.
#[test]
fn an_argv_form_and_a_split_line_pass() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "sleep", "600"]);
    tm("new-window -d -t b -n lead sleep 600");
    tm("echo new-session -d cat");
    let data = "rig.tmux(&[\"new-session\", \"-d\", \"sleep 600\"]);";
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Argv, "new-session", ""),
            (Class::Argv, "new-window", ""),
        ],
    );
}

/// Section 6 item 3. `exec`, a bare shell and an empty command pass. Zero positionals do too.
#[test]
fn exec_a_shell_and_an_empty_command_pass() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "exec sleep 600"]);
    rig.tmux(&["new-window", "-d", "FOO=1 exec sleep 600"]);
    rig.tmux(&["split-window", "-d", "exec /bin/sh"]);
    rig.tmux(&["respawn-pane", "-k", "/bin/sh"]);
    rig.tmux(&["respawn-window", "-k", "sh -i"]);
    rig.tmux(&["new-session", "-d", ""]);
    rig.tmux(&["new-window", "-d", "dash"]);
    rig.tmux(&["split-window", "-d", "/usr/bin/fish -l"]);
    rig.tmux(&["respawn-pane", "-k", "FOO=1 /bin/sh"]);
    rig.tmux(&["new-session", "-d", "-s", "only"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Safe, "new-session", "exec sleep 600"),
            (Class::Safe, "new-window", "FOO=1 exec sleep 600"),
            (Class::Safe, "split-window", "exec /bin/sh"),
            (Class::Safe, "respawn-pane", "/bin/sh"),
            (Class::Safe, "respawn-window", "sh -i"),
            (Class::Safe, "new-session", ""),
            (Class::Safe, "new-window", "dash"),
            (Class::Safe, "split-window", "/usr/bin/fish -l"),
            (Class::Safe, "respawn-pane", "FOO=1 /bin/sh"),
            (Class::NoCommand, "new-session", ""),
        ],
    );
}

/// Section 6 item 4. A compound command, a redirect, a history bang or a newline passes.
#[test]
fn a_compound_or_redirected_command_passes() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "printf x; sleep 600"]);
    rig.tmux(&["new-window", "-d", "cat -u > f"]);
    rig.tmux(&["split-window", "-d", "cd d && sleep 600"]);
    rig.tmux(&["respawn-pane", "-k", "sleep 600; :"]);
    rig.tmux(&["respawn-window", "-k", "! sleep 1"]);
    rig.tmux(&["new-session", "-d", "sleep 1 | cat"]);
    rig.tmux(&["new-window", "-d", "echo `date`"]);
    rig.tmux(&["split-window", "-d", "echo $(date)"]);
    rig.tmux(&["respawn-pane", "-k", "sleep 600\nsleep 1"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Safe, "new-session", "printf x; sleep 600"),
            (Class::Safe, "new-window", "cat -u > f"),
            (Class::Safe, "split-window", "cd d && sleep 600"),
            (Class::Safe, "respawn-pane", "sleep 600; :"),
            (Class::Safe, "respawn-window", "! sleep 1"),
            (Class::Safe, "new-session", "sleep 1 | cat"),
            (Class::Safe, "new-window", "echo `date`"),
            (Class::Safe, "split-window", "echo $(date)"),
            (Class::Safe, "respawn-pane", "sleep 600\nsleep 1"),
        ],
    );
}

/// Section 6 item 5. One simple command, with or without a leading assignment, is a violation.
#[test]
fn a_simple_command_without_exec_is_a_violation() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "FOO=1 sleep 600"]);
    rig.tmux(&["new-window", "-d", "sleep 600 # c"]);
    rig.tmux(&["split-window", "-d", "/abs/script"]);
    rig.tmux(&["respawn-pane", "-k", "cat"]);
    rig.tmux(&["respawn-window", "-k", "env -u TMUX tmux attach -t s"]);
    rig.tmux(&["new-session", "-d", "sleep exec 1"]);
    rig.tmux(&["new-window", "-d", "FOO=1 BAR=2 sleep 600"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Violation, "new-session", "FOO=1 sleep 600"),
            (Class::Violation, "new-window", "sleep 600 # c"),
            (Class::Violation, "split-window", "/abs/script"),
            (Class::Violation, "respawn-pane", "cat"),
            (
                Class::Violation,
                "respawn-window",
                "env -u TMUX tmux attach -t s",
            ),
            (Class::Violation, "new-session", "sleep exec 1"),
            (Class::Violation, "new-window", "FOO=1 BAR=2 sleep 600"),
        ],
    );
}

/// Section 6 item 6. The orphanask tail stays one string. `exec` in that string passes.
#[test]
fn the_orphanask_tail_keeps_its_command_whole() {
    let body = r#"fn f() {
    world.tmux("split-window -d -P -F #{pane_id} -t", &[&seat.pane, "sleep 600"]);
    world.tmux("split-window -d -P -F #{pane_id} -t", &[&seat.pane, "exec sleep 600"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Violation, "split-window", "sleep 600"),
            (Class::Safe, "split-window", "exec sleep 600"),
        ],
    );
}

/// Section 6 item 7. One word after the flags of a split line is a violation.
#[test]
fn a_one_word_command_in_a_split_line_is_a_violation() {
    let body = r#"fn f() {
    tm("new-session -d -s x cat");
}
"#;
    let outcome = scan_body(body);
    let start = only(&outcome);
    assert_eq!(start.class, Class::Violation);
    assert_eq!(start.verb, "new-session");
    assert_eq!(start.command, "cat");
}

/// Section 6 item 8. `-n` takes a value. `-P` is boolean, so the next word is the command.
#[test]
fn a_flag_that_takes_a_value_is_not_a_command() {
    let body = r#"fn f() {
    rig.tmux(&["new-window", "-d", "-n", "sleep 600"]);
    rig.tmux(&["new-window", "-d", "-P", "sleep 600"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::NoCommand, "new-window", ""),
            (Class::Violation, "new-window", "sleep 600"),
        ],
    );
}

/// Section 6 item 9. A pane start inside `assert!` or `vec!` is visible.
#[test]
fn a_pane_start_inside_a_macro_is_seen() {
    let body = r#"fn f() {
    assert!(rig.tmux(&["new-session", "-d", "sleep 600"]).0);
    let _ = vec!["new-window", "-d", "cat"];
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Violation, "new-session", "sleep 600"),
            (Class::Violation, "new-window", "cat"),
        ],
    );
}

/// Section 6 item 10. A format binding resolves. A call stays unresolved and does not fail.
#[test]
fn a_format_binding_resolves_and_a_call_stays_unresolved() {
    let body = r#"fn earlier() {
    let command = "exec sleep 1";
}
fn later(n: u32) {
    let command = format!("sleep {}", n);
    rig.tmux(&["new-session", "-d", &command]);
}
fn with_mut(n: u32) {
    let mut held = format!("sleep {}", n);
    rig.tmux(&["new-session", "-d", &held]);
}
fn defines_shared() {
    let shared = "cat";
}
fn uses_shared() {
    rig.tmux(&["new-window", "-d", shared.as_str()]);
}
fn uses_bare() {
    let bare = "true";
    rig.tmux(&["split-window", "-d", bare]);
}
fn hidden(n: u32) {
    let command = format!("sleep {}", n);
    let command = helper();
    rig.tmux(&["respawn-window", "-k", &command]);
}
fn unresolved() {
    rig.tmux(&["respawn-pane", "-k", &helper()]);
}
"#;
    let outcome = scan_body(body);
    expect_rows(
        &outcome,
        &[
            (Class::Violation, "new-session", "sleep {}"),
            (Class::Violation, "new-session", "sleep {}"),
            (Class::Violation, "new-window", "cat"),
            (Class::Violation, "split-window", "true"),
            (Class::Unresolved, "respawn-window", "&command"),
            (Class::Unresolved, "respawn-pane", "&helper()"),
        ],
    );
    assert_eq!(outcome.violations.len(), 4);
}

/// Section 6 item 11. A matching row suppresses every equal site. A miss is stale.
#[test]
fn an_allow_list_entry_suppresses_only_its_site_and_a_miss_is_stale() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "sleep 600"]);
    rig.tmux(&["new-session", "-d", "sleep 600"]);
    rig.tmux(&["new-window", "-d", "cat"]);
    rig.tmux(&["split-window", "-d", "exec sleep 600"]);
}
"#;
    let outcome = pane_exec::scan(
        &[(PATH, body)],
        &[
            (PATH, "sleep 600", "product argv, not a pane start"),
            (PATH, "exec sleep 600", "this start is already safe"),
            ("tests/it/missing.rs", "sleep 600", "no such file"),
        ],
    );
    expect_rows(
        &outcome,
        &[
            (Class::Violation, "new-session", "sleep 600"),
            (Class::Violation, "new-session", "sleep 600"),
            (Class::Violation, "new-window", "cat"),
            (Class::Safe, "split-window", "exec sleep 600"),
        ],
    );
    assert_eq!(outcome.violations.len(), 1);
    assert_eq!(outcome.violations[0].command, "cat");
    assert_eq!(
        outcome.stale,
        vec![
            (
                PATH.to_owned(),
                "exec sleep 600".to_owned(),
                "this start is already safe".to_owned(),
            ),
            (
                "tests/it/missing.rs".to_owned(),
                "sleep 600".to_owned(),
                "no such file".to_owned(),
            ),
        ]
    );
}

/// Section 6 item 12. Each pane-start verb is recognised. `-k` does not take a value.
#[test]
fn every_pane_start_verb_is_recognised() {
    let body = r#"fn f() {
    rig.tmux(&["new-session", "-d", "sleep 1"]);
    rig.tmux(&["new-window", "-d", "sleep 1"]);
    rig.tmux(&["split-window", "-d", "sleep 1"]);
    rig.tmux(&["respawn-pane", "-k", "sleep 1"]);
    rig.tmux(&["respawn-window", "-k", "sleep 1"]);
}
"#;
    expect_rows(
        &scan_body(body),
        &[
            (Class::Violation, "new-session", "sleep 1"),
            (Class::Violation, "new-window", "sleep 1"),
            (Class::Violation, "split-window", "sleep 1"),
            (Class::Violation, "respawn-pane", "sleep 1"),
            (Class::Violation, "respawn-window", "sleep 1"),
        ],
    );
}

fn assert_exempt_seed() {
    let rows: Vec<(&str, &str)> = pane_exec::EXEC_EXEMPT
        .iter()
        .map(|(path, command, reason)| {
            assert!(!reason.is_empty(), "an EXEC_EXEMPT reason is empty");
            (*path, *command)
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (SESSION_TMUX, "/m/watchdog"),
            (SESSION_TMUX, "/m/events-tail"),
        ]
    );
}

/// Path, command, verb and class only. A line pin would fail after any edit above the seed.
fn assert_seed(outcome: &Outcome, command: &str, verb: &str) {
    let found: Vec<&Start> = outcome
        .starts
        .iter()
        .filter(|start| start.path == SESSION_TMUX && start.command == command)
        .collect();
    assert_eq!(found.len(), 1, "{command} in {SESSION_TMUX}: {found:?}");
    assert_eq!(found[0].path, SESSION_TMUX, "{command} path");
    assert_eq!(found[0].command, command, "{command} command");
    assert_eq!(found[0].verb, verb, "{command} verb");
    assert_eq!(found[0].class, Class::Violation, "{command} class");
    let leaked = outcome
        .violations
        .iter()
        .any(|start| start.path == SESSION_TMUX && start.command == command);
    assert!(
        !leaked,
        "{command} stays out of the violations by EXEC_EXEMPT"
    );
}

/// Section 6 item 13. On `b5f9a304` this is RED and names the unexempted sites.
#[test]
fn the_real_tree_has_no_violation_outside_the_seeded_allow_list() {
    assert_exempt_seed();
    let files: Vec<(&str, &str)> = crate::support::source_view::tree()
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let outcome = pane_exec::scan(&files, pane_exec::EXEC_EXEMPT);
    assert!(
        outcome.starts.len() > 300,
        "scanned {} pane starts; an empty scan must not pass",
        outcome.starts.len()
    );
    assert_seed(&outcome, "/m/watchdog", "split-window");
    assert_seed(&outcome, "/m/events-tail", "respawn-pane");
    assert!(
        outcome.stale.is_empty(),
        "stale EXEC_EXEMPT: {:?}",
        outcome.stale
    );
    if outcome.violations.is_empty() {
        for start in &outcome.starts {
            eprintln!(
                "pane-start {}:{} {}",
                start.path,
                start.line,
                class_name(start.class)
            );
        }
    }
    let sites = outcome
        .violations
        .iter()
        .map(site_line)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(outcome.violations.is_empty(), "{FAILURE}\n{sites}");
}
