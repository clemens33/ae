//! Frozen acceptance: no text of ae talks a user into deleting the agents'
//! conversations.
//!
//! With `purge_agent_history = true` a plain `ae end` also deletes the
//! conversation files. So a sentence in which ae itself proposes to end a
//! session as the way out names `ae end <name> --keep-history`. The census
//! reads every string literal of the product and accepts two things only: the
//! flag, or a row of [`REVIEWED`] with its reason. The last two tests pin the
//! commands of an agent that ae shows to the owner, which no literal holds.
//!
//! Known limit: the census knows the words in [`COMMANDS`] and [`PHRASES`]. A
//! sentence that proposes an end in other words is a matter for the review.

use std::collections::BTreeSet;
use std::ops::Range;

use proc_macro2::{TokenStream, TokenTree};
use syn::Lit;

use super::orchrename_rename_spec::{dispatcher, live, refuses};
use super::relay_chat_spec::words;
use super::renametell_routing_spec::{A, B, Rig};

const KEEP: &str = "--keep-history";
const PURGE: &str = "--purge-history";

/// The re-run advice of a running end takes the history choice of the first
/// call from a variable of this name: a keep plan prints `--keep-history`, a
/// typed purge prints `--purge-history`, a purge from the config prints no
/// flag. `safeend_refusals_spec` proves the four values on two failures.
const CHOICE: &str = "{history}";

/// The options of `ae end` that take the next word as their value.
const VALUED: [&str; 4] = ["--reason", "--pane", "--expect-uuid", "--owner-input"];

/// The commands that end a session. The last one is built from a verb.
const COMMANDS: [&str; 3] = ["ae end", "ae rm", "ae {verb}"];

/// The words that propose an end without the command, in lower case.
const PHRASES: [&str; 6] = [
    "end it",
    "end the session",
    "end this session",
    "end that session",
    "end your session",
    "or end '{",
];

/// Texts that name an end without the flag: the text, and why it may stay.
/// Rows go by text, never by line, so moved code does not touch them.
const REVIEWED: [(&str, &str); 17] = [
    (
        "(claude/codex/agy token history; purge: ae end --purge-history)",
        "says that the files were kept, and how a reader who wants to deletes them",
    ),
    (
        "To end a session and delete its archive: ae end --purge-history <name>",
        "answers a reader who typed the purge flag",
    ),
    (
        "ae end|rm [-f] [--purge-history|--keep-history] [name]",
        "the usage text: it lists both history flags",
    ),
    (
        "'ae end all')",
        "the usage text: it lists the form beside both history flags",
    ),
    (
        "the memory, end it, and relaunch",
        "the help of a restart: it says what the command does, no way out",
    ),
    (
        "--assume-stopped is an 'ae end' acknowledgement",
        "says what a flag is for and proposes no end",
    ),
    ("ae rm has no bound form", "says that a form does not exist"),
    (
        "'ae end' commits",
        "tells an agent what an end does with its work, no way out",
    ),
    (
        "only via 'ae end' (",
        "tells an agent how its work reaches the project, no way out",
    ),
    (
        "end it with that instance's own ae command (end {name} --keep-history)",
        "the command of a named instance, with the flag",
    ),
    ("do not run ae end again", "says not to run it"),
    ("so ae end cannot be retried", "says that it cannot run"),
    (
        "ae end refuses too",
        "says that an end does not help while the folder is gone",
    ),
    (
        "the same ae end command, with its history flag",
        "repeats the typed command where the plan is not known",
    ),
    (
        "a restart would end it",
        "a tool in a pane ends, not a session",
    ),
    (
        "end it yourself, then re-run the reseat",
        "a tool in a pane ends, not a session",
    ),
    (
        "This will END the session:",
        "the question before an end that the user typed",
    ),
];

/// Every string literal of `text` with its line, escapes and joined lines
/// resolved as the compiler resolves them.
fn literals(file: &str, text: &str) -> Vec<(usize, String)> {
    let tokens = text
        .parse::<TokenStream>()
        .unwrap_or_else(|why| panic!("{file} does not lex: {why}"));
    let mut found = Vec::new();
    collect(tokens, &mut found);
    found
}

fn collect(tokens: TokenStream, found: &mut Vec<(usize, String)>) {
    for tree in tokens {
        match tree {
            TokenTree::Group(group) => collect(group.stream(), found),
            TokenTree::Literal(literal) => {
                let line = literal.span().start().line;
                if let Lit::Str(value) = Lit::new(literal) {
                    found.push((line, value.value()));
                }
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

fn in_word(neighbour: Option<char>) -> bool {
    neighbour.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// Where `needle` stands in `text` as words of its own.
fn stands(text: &str, needle: &str) -> Vec<Range<usize>> {
    text.match_indices(needle)
        .map(|(at, found)| at..at + found.len())
        .filter(|at| {
            !in_word(text[..at.start].chars().next_back())
                && (needle.ends_with('{') || !in_word(text[at.end..].chars().next()))
        })
        .collect()
}

/// The rest of the command that starts at `from`, up to the mark that closes
/// it. A quote after a space opens an argument, any other quote closes the
/// command.
fn command_tail(text: &str, from: usize) -> &str {
    let tail = &text[from..];
    let mut quoted = false;
    let mut before = None;
    for (at, c) in tail.char_indices() {
        let closes = match c {
            '\'' if quoted => {
                quoted = false;
                false
            }
            '\'' if before == Some(' ') => {
                quoted = true;
                false
            }
            '\'' | '(' | ')' | '`' | ',' | ';' | '\n' => !quoted,
            '.' => !quoted && tail[at..].starts_with(". "),
            _ => false,
        };
        if closes {
            return &tail[..at];
        }
        before = Some(c);
    }
    tail
}

/// Whether the command whose words are `tail` keeps the conversations. `ae end`
/// obeys the LAST history flag, so that one decides. Trailing prose never
/// counts: a flag counts only as a word of its own, outside quotes, and never
/// as the value of the option before it.
fn keeps(tail: &str) -> bool {
    let mut quote = None;
    let mut words = tail
        .split(|c: char| {
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && (c == '\'' || c == '"') {
                quote = Some(c);
            }
            quote.is_none() && c.is_whitespace()
        })
        .filter(|word| !word.is_empty());
    let mut kept = false;
    while let Some(word) = words.next() {
        let word = word.trim_end_matches('.');
        if VALUED.contains(&word) {
            words.next();
        } else if word == KEEP || word.ends_with(CHOICE) {
            kept = true;
        } else if word == PURGE {
            kept = false;
        }
    }
    kept
}

/// Whether `text` gives a command that ends a session and keeps the
/// conversations.
fn names_a_keeping_end(text: &str) -> bool {
    COMMANDS
        .iter()
        .flat_map(|head| stands(text, head))
        .any(|at| keeps(command_tail(text, at.end)))
}

/// The sentence around `at`.
fn sentence(text: &str, at: &Range<usize>) -> String {
    let from = text[..at.start].rfind(". ").map_or(0, |dot| dot + 2);
    let to = text[at.end..]
        .find(". ")
        .map_or(text.len(), |dot| at.end + dot);
    text[from..to].to_owned()
}

/// Every place in `text` that proposes an end without the flag.
fn plain_ends(text: &str) -> Vec<Range<usize>> {
    let commands = COMMANDS.iter().flat_map(|head| stands(text, head));
    let mut found: Vec<Range<usize>> = commands
        .filter(|at| !keeps(command_tail(text, at.end)))
        .collect();
    let lower = text.to_ascii_lowercase();
    let phrases = PHRASES.iter().flat_map(|phrase| stands(&lower, phrase));
    found.extend(phrases.filter(|at| !names_a_keeping_end(&sentence(text, at))));
    found
}

/// The rows of `rows` that cover the place `at`. A row without a reason
/// covers nothing.
fn covering(text: &str, at: &Range<usize>, rows: &[(&str, &str)]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, (_, reason))| !reason.trim().is_empty())
        .filter(|(_, (pattern, _))| {
            text.match_indices(*pattern)
                .any(|(from, found)| (from..from + found.len()).contains(&at.start))
        })
        .map(|(index, _)| index)
        .collect()
}

/// The places of one file that neither carry the flag nor stand in `rows`,
/// and the rows that covered a place.
fn judge(file: &str, text: &str, rows: &[(&str, &str)]) -> (Vec<String>, BTreeSet<usize>) {
    let mut open = Vec::new();
    let mut used = BTreeSet::new();
    for (line, literal) in literals(file, text) {
        for at in plain_ends(&literal) {
            let covers = covering(&literal, &at, rows);
            if covers.is_empty() {
                open.push(format!("{file}:{line}: {}", sentence(&literal, &at)));
            }
            used.extend(covers);
        }
    }
    (open, used)
}

/// Every place of the product that proposes an end names `--keep-history` or
/// stands in the reviewed list.
#[test]
fn every_proposed_end_keeps_the_conversations() {
    let product = crate::support::source_view::product();
    let open: Vec<String> = product
        .files
        .iter()
        .flat_map(|file| judge(&file.path, &file.text, &REVIEWED).0)
        .collect();
    assert!(
        open.is_empty(),
        "with purge_agent_history = true a plain `ae end` deletes the agents' conversations. \
         Write `ae end <name> {KEEP}` in these {} places, or add a REVIEWED row with a \
         reason:\n{}",
        open.len(),
        open.join("\n")
    );
}

/// A reviewed row that covers no text any more goes, so the list stays short.
#[test]
fn every_reviewed_row_still_covers_a_text() {
    let product = crate::support::source_view::product();
    let used: BTreeSet<usize> = product
        .files
        .iter()
        .flat_map(|file| judge(&file.path, &file.text, &REVIEWED).1)
        .collect();
    let stale: Vec<&str> = REVIEWED
        .iter()
        .enumerate()
        .filter(|(index, _)| !used.contains(index))
        .map(|(_, (pattern, _))| *pattern)
        .collect();
    assert!(
        stale.is_empty(),
        "these REVIEWED rows cover no product text: {stale:#?}"
    );
}

/// Negative control: the census finds a plain advice, also one split over two
/// string lines, one built from a verb and one that names no command.
#[test]
fn the_census_finds_each_shape_of_a_plain_advice() {
    let shapes = [
        r#"fn f() { say!("fix the row, or run ae end {name}."); }"#,
        "fn f() { say!(\"fix the row, or run ae \\\n     end {name}.\"); }",
        "fn f() { say!(\"fix the row, or end the \\\n     session\"); }",
        r#"fn f() { say!("retry with ae {verb} {name}"); }"#,
        r#"fn f() { say!("repair or end it"); }"#,
        r#"fn f() { say!("End it first."); }"#,
        r#"fn f() { say!("repair or end '{peer}' first"); }"#,
        r#"fn f() { say!("run ae rm {name}, or ae end other --keep-history"); }"#,
        r#"fn f() { say!("run ae end {name}. The flag --keep-history exists."); }"#,
        r#"fn f() { say!("run ae end {name} --keep-history --purge-history"); }"#,
        r#"fn f() { say!("run ae end {name} (optional --keep-history)"); }"#,
        r#"fn f() { say!("fix the row or run ae end --purge-history {name}"); }"#,
        r#"fn f() { say!("or end the session, --keep-history exists"); }"#,
        r#"fn f() { say!("run 'ae end {name}' --keep-history"); }"#,
        r#"fn f() { say!("run ae end {name} --reason --keep-history"); }"#,
        r#"fn f() { say!("run ae end {name} --reason 'no --keep-history here'"); }"#,
    ];
    for text in shapes {
        for moved in [text.to_owned(), format!("\n\n\n{text}")] {
            let (open, _) = judge("inline.rs", &moved, &REVIEWED);
            assert_eq!(open.len(), 1, "{moved}\n{open:?}");
        }
    }
}

/// The other side of the control: a text with the flag passes, words that
/// only contain a needle are no hit, and a row counts only with a reason.
#[test]
fn the_census_accepts_the_flag_and_a_row_with_a_reason_only() {
    for text in [
        r#"fn f() { say!("fix the row, or end the session (ae end {name} --keep-history)."); }"#,
        "fn f() { say!(\"or end the session (ae end {name} \\\n     --keep-history)\"); }",
        r#"fn f() { say!("run ae end '{name}' --keep-history"); }"#,
        r#"fn f() { say!("run 'ae end {name} --keep-history' to end the session."); }"#,
        r#"fn f() { say!("run ae end --purge-history {name} --keep-history"); }"#,
        r#"fn f() { say!("run ae end {name} --reason 'all done' --keep-history"); }"#,
        r#"fn f() { say!("then re-run: ae end {name}{history}"); }"#,
        r#"fn f() { say!("it is stopped: ae end --assume-stopped{history} {name}"); }"#,
        r#"fn f() { say!("append it, send the session, ae ending, ae end-to-end"); }"#,
    ] {
        let (open, _) = judge("inline.rs", text, &[]);
        assert!(open.is_empty(), "{text}\n{open:?}");
    }
    let text = r#"fn f() { say!("do not run ae end again"); }"#;
    let row = |reason| [("do not run ae end again", reason)];
    assert_eq!(judge("inline.rs", text, &row("says not to")).0.len(), 0);
    assert_eq!(judge("inline.rs", text, &row(" ")).0.len(), 1);
    assert_eq!(judge("inline.rs", text, &[]).0.len(), 1);
}

const OTHER: &str = "safeend-other";
const TARGET: &str = "safeend-target";

/// The command the refusal hands to the owner, for the words an agent typed:
/// without a history flag ae adds the keep flag, a typed flag stays as typed.
fn owner_forms() -> [(Vec<&'static str>, String); 4] {
    [
        (vec!["end", TARGET], format!("ae end {TARGET} {KEEP}")),
        (
            vec!["rm", TARGET, "-f"],
            format!("ae rm {TARGET} -f {KEEP}"),
        ),
        (
            vec!["rm", TARGET, "--purge-history"],
            format!("ae rm {TARGET} --purge-history"),
        ),
        (vec!["rm", TARGET, KEEP], format!("ae rm {TARGET} {KEEP}")),
    ]
}

/// An ordinary seat that types an end of another session is refused, and the
/// command that ae shows to the owner keeps the conversations.
#[test]
fn an_ordinary_seats_end_is_shown_to_the_owner_with_the_keep_flag() {
    let rig = Rig::new("se-seat");
    let [caller, _] = rig.create(OTHER, A);
    rig.create(TARGET, B);
    for (args, owner) in owner_forms() {
        let out = rig.run(&args, Some(&caller));
        refuses(&out);
        let text = words(&out);
        assert!(
            text.contains(&format!("in the owner's own terminal: {owner};")),
            "{args:?}: {text}"
        );
        assert!(live(&rig, TARGET));
    }
}

/// The same for the orchestrator seat: its `rm` and its fleet end.
#[test]
fn the_orchestrators_end_is_shown_to_the_owner_with_the_keep_flag() {
    let rig = Rig::new("se-orch");
    let caller = dispatcher(&rig);
    rig.create(TARGET, B);
    let fleet = (vec!["end", "all", "-f"], format!("ae end all -f {KEEP}"));
    let forms = owner_forms()
        .into_iter()
        .filter(|(args, _)| args[0] == "rm");
    for (args, owner) in forms.chain([fleet]) {
        let out = rig.run(&args, Some(&caller));
        refuses(&out);
        let text = words(&out);
        assert!(
            text.contains(&format!("in the owner's own terminal: {owner}.")),
            "{args:?}: {text}"
        );
        assert!(live(&rig, TARGET));
    }
}
