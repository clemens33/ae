//! Stand-ins for a tool that ends at its start (slice bdead), and the shells of their panes.
//!
//! [`CODEX`], [`CLAUDE`] and [`OPENCODE`] are what the real clients printed for `--nope-flag` on
//! 2026-12-30: Codex 0.180.0, Claude Code 2.1.358 and `OpenCode` 2.6.7, the last one shortened to
//! the lines that a careless choice of the reason takes.

#![allow(
    clippy::disallowed_methods,
    reason = "the stand-ins are files of the calling fixture, in its own scratch"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use ae::events::Event;

/// Its last line names no cause.
pub(crate) const CODEX: &str = "\
error: unexpected argument '--nope-flag' found

  tip: to pass '--nope-flag' as a value, use '-- --nope-flag'

Usage: codex [OPTIONS] [PROMPT]
       codex [OPTIONS] <COMMAND> [ARGS]

For more information, try '--help'.
";
/// The cause in [`CODEX`].
pub(crate) const CODEX_SAYS: &str = "error: unexpected argument '--nope-flag' found";
/// All that Codex prints for `codex resume` with an unknown conversation. It is longer than a row in
/// a pane of three seats, which share 200 columns.
pub(crate) const LOST: &str = "ERROR: No saved session found with ID 00000000-0000-4000-8000-000000000000. Run `codex resume` without an ID to choose from existing sessions.";
/// The cause in [`CLAUDE`], its only line.
pub(crate) const CLAUDE_SAYS: &str = "error: unknown option '--nope-flag'";
pub(crate) const CLAUDE: &str = "error: unknown option '--nope-flag'\n";
/// Its help names `error` long before the cause, which stands below a line of that one word.
pub(crate) const OPENCODE: &str = "\
DESCRIPTION
  OpenCode command line interface

USAGE
  opencode <subcommand> [flags] [<directory>]

GLOBAL FLAGS
  --help, -h                                                          Show help information
  --log-level <all|trace|debug|info|warn|warning|error|fatal|none>    Sets the minimum log level

ERROR
  Unrecognized flag: --nope-flag in command opencode
";

/// How the words of a dead alert begin.
pub(crate) const DEAD: &str = "agent process dead — dropped to shell";

/// The shell of a new pane, as the tmux option `default-command`. Its prompt has two lines, as many
/// a fish or zsh prompt: the folder with its branch, then a sign. The prompt that comes back is not
/// what the tool said, although its branch is named after an error.
pub(crate) const SHELL: &str = "exec env 'PS1=me@host ~/proj (fix-error-text)\n$ ' /bin/sh";

/// [`SHELL`], but its prompt shows the exit code, as the stock prompt of fish does after a failure.
/// So the prompt that comes back differs from the one before the typed line.
pub(crate) const CODE_SHELL: &str =
    "exec env 'PS1=me@host ~/proj (fix-error-text)\n[$?] $ ' /bin/sh";

/// [`SHELL`], which draws its prompt half a second late as soon as the file `late` exists.
pub(crate) fn late_prompt(late: &Path) -> String {
    let wait = format!("PS1=$(test -e \"{}\" && sleep 0.5)me@host", late.display());
    SHELL.replace("PS1=me@host", &wait)
}

/// A shell that runs the perl words `first` before it reads a line. tmux names it `zsh` all the
/// time, and its pane has no other process. `dir` keeps the program.
pub(crate) fn slow_shell(dir: &Path, first: &str) -> String {
    let zsh = dir.join("zsh");
    assert!(
        std::fs::copy("/usr/bin/perl", &zsh).is_ok(),
        "SETUP: a program named zsh"
    );
    crate::warm::perl(&zsh);
    format!("exec '{}' -e '{first}; exec \"/bin/sh\"'", zsh.display())
}

/// The program at `path` runs `body` in a shell.
pub(crate) fn script(path: &Path, body: &str) {
    let made = std::fs::write(path, format!("#!/bin/sh\n{body}"))
        .and_then(|()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)));
    assert!(made.is_ok(), "SETUP: {}: {made:?}", path.display());
    crate::warm::script(path);
}

/// The release probe calls the executable alone. Keep the pane process named claude.
pub(crate) fn claude_release(bin: &Path, release: &str) {
    let client = bin.with_extension("native").join("claude");
    assert!(std::fs::create_dir(bin.with_extension("native")).is_ok());
    assert!(std::fs::rename(bin, &client).is_ok());
    let body = format!(
        "if [ \"$1\" = --version ]; then echo '{release} (Claude Code)'; exit 0; fi\nexec '{}' \"$@\"",
        client.display()
    );
    script(bin, &body);
}

/// The program at `path` prints `text` and ends, as a client does with a wrong flag.
pub(crate) fn ends(path: &Path, text: &str) {
    ends_after(path, 0, text);
}

/// [`ends`], but `secs` seconds after its start.
pub(crate) fn ends_after(path: &Path, secs: u32, text: &str) {
    let body = format!("sleep {secs}\ncat <<'TEXT'\n{text}TEXT\nexit 2\n");
    script(path, &body);
}

/// The words of the one dead alert of the seat `name` in `slot`. The alert is the watchdog's own
/// record, routed to the slot. No later `spawn` or start row of the seat closes it.
#[track_caller]
pub(crate) fn mark(journal: &str, session: &str, (name, slot): (&str, &str)) -> String {
    let rows: Vec<Event> = journal
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|row| row.target.as_deref() == Some(name))
        .collect();
    let marks: Vec<&Event> = rows.iter().filter(|row| row.action == "alert").collect();
    assert_eq!(marks.len(), 1, "one dead alert of {name}: {journal}");
    let last = |wanted: fn(&str) -> bool| rows.iter().rposition(|row| wanted(&row.action));
    assert!(
        last(|action| action == "alert")
            > last(|action| action == "spawn" || action.starts_with("conversation-")),
        "the alert of {name} follows its start: {journal}"
    );
    assert_eq!(
        (
            marks[0].actor.as_str(),
            marks[0].target_slot.value(),
            marks[0].target_session.value()
        ),
        ("watchdog", Some(slot), Some(session)),
        "{journal}"
    );
    marks[0].summary.clone().unwrap_or_default()
}
