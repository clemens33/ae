//! Sentences of the documents that were wrong, or that a ruling ends (#321, #122, #22, #71, #12).
//!
//! ORACLE: the behaviour that each issue names. A resume cuts the journal to its newest 1000 lines
//! and writes a new file for that, the board reads `OpenCode` too, doctor judges a release that is
//! newer than the measured one, a reboot starts the new session in its own process, and the digest
//! names the slot and the pane of each seat. The old sentence goes, and one sentence says the
//! truth. Only its key words are agreed, the rest of the words is free.

const INSTALL: &str = include_str!("../../docs/getting-started/install.md");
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

/// One entry of a help text: the line that starts with `usage` and the lines indented below it.
fn entry(text: &str, usage: &str) -> String {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let mut lines = text
        .lines()
        .skip_while(|line| !line.trim_start().starts_with(usage));
    let head = lines
        .next()
        .unwrap_or_else(|| panic!("no entry for {usage}"));
    let below = lines.take_while(|line| indent(line) > indent(head));
    std::iter::once(head)
        .chain(below)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The two texts that explain the commands: `ae help` and its copy in the reference.
const HELP: [(&str, &str); 2] = [("ae help", ae::entry::HELP), ("commands.md", COMMANDS)];

/// A local session, the default, works in the project itself. Its end commits and pushes nothing,
/// so the help promises the push only to the two launches that make a workspace.
#[test]
fn the_help_of_an_end_promises_a_push_only_to_a_managed_workspace() {
    for (place, text) in HELP {
        let end = flat(&entry(text, "ae end|rm "));
        let pushes: Vec<&str> = end
            .split(". ")
            .filter(|sentence| sentence.contains("push"))
            .collect();
        assert!(!pushes.is_empty(), "{place}: {end}");
        for sentence in pushes {
            assert!(
                sentence.contains("--copy") && sentence.contains("--worktree"),
                "{place}: {sentence}"
            );
        }
    }
}

/// Without a terminal nothing can attach, so the start prints the command that does. The sentence
/// names that condition, because `--no-attach` prints the command too.
#[test]
fn the_help_of_a_start_says_what_happens_without_a_terminal() {
    for (place, text) in HELP {
        let start = entry(text, "ae <name> ");
        assert!(
            says(&start, &["without a terminal", "print", "attach command"]),
            "{place}: {start}"
        );
    }
}

/// README, "Before you start" and the question of `ae init` use the same words,
/// for what "yes" asks of the project and for what "no" means per tool, and both
/// pages name `ae init --ask-first`. "No" does not stop Codex inside its
/// workspace, so no page says that every tool asks first. The other three entry
/// pages say that `ae init` asks, and none sends the reader into the file for it.
#[allow(
    clippy::disallowed_methods,
    reason = "reads tracked pages at run time, because one of them can be missing on a base"
)]
#[test]
fn askfirst_the_first_pages_use_the_words_of_the_question() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let page = |name: &str| {
        let text = std::fs::read_to_string(root.join(name)).unwrap_or_default();
        // A tag goes, its words stay.
        let (first, rest) = text.split_once('<').unwrap_or((&text, ""));
        let rest = rest
            .split('<')
            .map(|part| part.split_once('>').map_or(part, |(_, words)| words));
        let text: String = std::iter::once(first).chain(rest).collect();
        flat(&text.replace("**", ""))
    };
    for name in ["README.md", "docs/getting-started/before-you-start.md"] {
        let text = page(name);
        for words in [
            "May agents run commands and change files without asking you?",
            "1) yes fewer stops. Use it in a project that is in git.",
            "2) no each tool uses its own safety rules. You answer in the agent's pane.",
            "Claude Code asks before commands and file changes.",
            "Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.",
            "Muse Code uses its own prompts.",
            "ae init --ask-first",
        ] {
            assert!(text.contains(words), "{name}: {words}");
        }
        assert!(!text.contains("ask you first"), "{name}");
    }
    for name in [
        "docs/getting-started/quick-start.md",
        "docs/index.md",
        "overrides/home.html",
    ] {
        let text = page(name);
        assert!(text.contains("ae init asks"), "{name}: the question");
        assert!(!text.contains("Change it after ae init"), "{name}");
        assert!(!text.contains("Change that first"), "{name}");
    }
    assert!(
        COMMANDS.contains("[--ask-first]"),
        "commands.md: the usage of ae init"
    );
}

/// The first pages against the program: `ae init --colead` takes a profile, `spawn` takes a
/// directory, a lone helper word starts nothing, ae answers the folder question of codex too, and
/// a client that starts for the first time can ask something that only its pane shows.
#[test]
fn the_first_pages_say_what_the_program_does() {
    const README: &str = include_str!("../../README.md");
    const QUICK: &str = include_str!("../../docs/getting-started/quick-start.md");
    const INSTALL: &str = include_str!("../../docs/getting-started/install.md");
    const CONFIG: &str = include_str!("../../docs/getting-started/config.md");

    assert!(
        README.contains("--colead <profile> adds a second lead"),
        "README.md: the flag takes a profile"
    );

    let gone = [
        "spawn has no --dir",
        "or ae <helper> ..., has no session and refuses with exit 2",
    ];
    assert_eq!(kept(QUICK, &gone), NOTHING);
    assert!(
        says(QUICK, &["spawn", "--dir <absolute path>"]),
        "quick-start.md: spawn takes a directory"
    );
    assert!(
        says(QUICK, &["helper", "exit", "2", "session", "name"]),
        "quick-start.md: a lone helper word refuses unless a session has that name"
    );

    let row = CONFIG
        .lines()
        .find(|line| line.starts_with("| `auto_trust` |"))
        .unwrap_or_default();
    assert!(
        says(row, &["folder-trust modal", "claude", "codex", "agy"]),
        "config.md, the table: {row}"
    );
    assert!(
        says(
            CONFIG,
            &[
                "The first is",
                "folder-trust modal",
                "claude",
                "codex",
                "agy"
            ]
        ),
        "config.md, the text below the table"
    );

    for (place, text) in [("README.md", README), ("quick-start.md", QUICK)] {
        assert!(
            says(text, &["client", "ask", "first"]),
            "{place}: a client can ask at its first start"
        );
        assert!(
            says(text, &["pane", "ae my-app --tmux"]),
            "{place}: where to answer"
        );
    }
    assert!(
        says(INSTALL, &["client", "ask", "first", "pane"]),
        "install.md: a client can ask at its first start"
    );
}

/// firstrun212, F4. `AE_VERSION=… curl … | bash` pins nothing, because the shell behind the pipe
/// never sees the variable. The page shows the form that works.
#[test]
fn the_install_page_shows_where_the_version_goes() {
    let pinned = INSTALL.lines().any(|line| {
        line.starts_with("curl ")
            && line.ends_with(" bash")
            && line.contains("/main/install | AE_VERSION=")
    });
    assert!(pinned, "no one-line install of a chosen release");
}
