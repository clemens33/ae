//! Sentences of the documents that were wrong, or that a ruling ends (#321, #122, #22, #71, #12).
//!
//! ORACLE: the behaviour that each issue names. A resume cuts the journal to its newest 1000 lines
//! and writes a new file for that, the board reads `OpenCode` too, doctor judges a release that is
//! newer than the measured one, a reboot starts the new session in its own process, and the digest
//! names the slot and the pane of each seat. The old sentence goes, and one sentence says the
//! truth. Only its key words are agreed, the rest of the words is free.

const COMMANDS: &str = include_str!("../../docs/reference/commands.md");
const ARCHITECTURE: &str = include_str!("../../docs/internals/architecture.md");
const BRIDGE: &str = include_str!("../../docs/internals/bridge-protocol.md");
const EVENTS: &str = include_str!("../../docs/internals/events.md");

/// One line, with single blanks and without backticks.
fn flat(text: &str) -> String {
    text.replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The part of a page from the line `heading` to the next heading of the same level.
fn section<'a>(page: &'a str, heading: &str) -> &'a str {
    let level = heading.split(' ').next().unwrap_or_default();
    let (_, rest) = page
        .split_once(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("no section {heading}"));
    rest.split(&format!("\n{level} "))
        .next()
        .unwrap_or_default()
}

/// Whether one sentence of `text` holds all these words. Case is free.
fn says(text: &str, words: &[&str]) -> bool {
    flat(text).to_lowercase().split(". ").any(|sentence| {
        words
            .iter()
            .all(|word| sentence.contains(&word.to_lowercase()))
    })
}

/// The sentences of `gone` that `text` still holds.
fn kept<'a>(text: &str, gone: &[&'a str]) -> Vec<&'a str> {
    let text = flat(text);
    gone.iter()
        .filter(|claim| text.contains(*claim))
        .copied()
        .collect()
}

const NOTHING: [&str; 0] = [];

/// #321: a bridge that believes the old sentence keeps its byte offset over a resume and loses its
/// place, because the cut journal is a new and shorter file.
#[test]
fn the_pages_of_the_journal_say_that_a_resume_cuts_it() {
    let footprint = section(EVENTS, "## Disk footprint");
    assert_eq!(kept(footprint, &["with no rotation"]), NOTHING);
    assert!(says(footprint, &["resume", "newest 1000"]), "{footprint}");
    assert_eq!(
        kept(
            BRIDGE,
            &[
                "ae does not rotate events.jsonl",
                "The file grows for the lifetime of the session",
                "Long sessions grow without rotation",
            ]
        ),
        NOTHING
    );
    assert!(
        says(BRIDGE, &["resume", "inode"]),
        "bridge-protocol.md: a resume can change the inode"
    );
}

/// #122: a reader of the old sentence expects a gap in place of the turns of an `OpenCode` seat.
#[test]
fn the_board_reference_names_every_client_that_it_reads() {
    let board = section(COMMANDS, "## `ae board`");
    let clients = [
        "the board reads",
        "Claude Code",
        "Codex",
        "Grok",
        "Muse",
        "Antigravity",
        "OpenCode",
    ];
    assert!(says(board, &clients), "{board}");
    // The list of `ae help` and its copy in the reference had the same gap.
    for (place, text) in [("ae help", ae::entry::HELP), ("commands.md", COMMANDS)] {
        assert_eq!(kept(text, &["Muse and Antigravity"]), NOTHING, "{place}");
        let (_, entry) = text
            .split_once("The filtered cross-fleet record: ")
            .unwrap_or_else(|| panic!("no entry of ae board in {place}"));
        let list = entry.split(')').next().unwrap_or_default();
        assert!(says(list, &clients[1..]), "{place}: {list}");
    }
}

/// #22: doctor judges a newer release now.
#[test]
fn the_reference_says_that_doctor_warns_of_a_newer_release() {
    assert_eq!(
        kept(COMMANDS, &["no release is judged old or new"]),
        NOTHING
    );
    assert!(
        says(
            COMMANDS,
            &["seat-version", "newer than the measured release"]
        ),
        "commands.md names the warning of doctor"
    );
}

/// #71: the exit code is the reboot's own. A reboot starts the new session in its own process and
/// attaches no terminal to it, so the sentences about an `exec` were wrong too.
#[test]
fn the_reboot_reference_says_when_a_reboot_fails() {
    let reboot = section(COMMANDS, "## `ae reboot [name]`");
    assert_eq!(
        kept(
            reboot,
            &[
                "execs into the launch",
                "Because of that exec",
                "may exec into the launch",
            ]
        ),
        NOTHING
    );
    assert_eq!(kept(ARCHITECTURE, &["may exec into the launch"]), NOTHING);
    assert!(
        says(reboot, &["fresh session", "does not start", "exits 1"]),
        "{reboot}"
    );
}

/// #12: a reader of the digest finds both members in the documented example.
#[test]
fn the_documented_digest_shows_the_slot_and_the_pane_of_a_seat() {
    let digest = section(COMMANDS, "### `--json` digest");
    let example = digest
        .split("```")
        .nth(1)
        .and_then(|text| text.strip_prefix("json\n"))
        .unwrap_or_else(|| panic!("no example: {digest}"));
    for member in [r#""slot": "main""#, r#""pane": "%"#] {
        assert!(example.contains(member), "{member}: {example}");
    }
}
