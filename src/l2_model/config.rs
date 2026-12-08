//! The two readers over ae's INI config.
//!
//! **Compact's three `[workspace]` values** (`main`, `workers`,
//! `purge_agent_history`) — [`read_workspace`], the original reader, kept exactly
//! as it was: compact needs three keys, so it reads three keys.
//!
//! **Identity v2** — [`read_identity`]: the `[clients]`
//! executable/config-home inventory, `[profiles]` commands, `[roster]`
//! name→profile bindings and the workspace seats, read with one per-line grammar.
//! The session launch's [`launch_plan`](crate::session_launch::launch_plan) validates
//! them BOTH directions into a typed
//! [`LaunchPlan`](crate::session_launch::LaunchPlan) before any session side effect
//! exists. The identity plan (alias-free names, profile as metadata) is the
//! authority for the rules pinned here.
//!
//! Still not a general config framework: `[prompt]`, `[telegram]`, the layout
//! and copy-mode keys stay with the glue's reader.

use std::fmt;
use std::io::Read as _;
use std::path::{Path, PathBuf};

mod roster_edit;
pub use roster_edit::{
    Applied, ApplyRefusal, ConfigSeen, RosterEdit, RosterEditRefusal, apply_roster_row,
    launchable_profiles, read_config_seen, roster_row_value, set_roster_row,
};

const CONFIG_MAX_BYTES: u64 = 1024 * 1024;

/// `O_NONBLOCK` for the config door's open, spelled per target because ae carries no `libc`: a
/// writerless FIFO at the selected path opens without waiting for a writer and is then refused by
/// its type. macOS SDK `sys/fcntl.h` `0x0004`; Linux uapi `asm-generic/fcntl.h` `0o4000`. Any other
/// target opens as before.
#[cfg(target_os = "macos")]
const CONFIG_OPEN_FLAGS: i32 = 0x0004;
#[cfg(target_os = "linux")]
const CONFIG_OPEN_FLAGS: i32 = 0o4000;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const CONFIG_OPEN_FLAGS: i32 = 0;

/// Read one selected INI file through the shared bounded config door.
pub(crate) fn read_selected(file: &Path) -> Result<String, ConfigError> {
    read_present(file)?.ok_or_else(|| ConfigError::Unreadable(file.to_owned()))
}

/// [`read_selected`] for a file that may be absent: `None` is no file, and every other failure
/// is [`ConfigError::Unreadable`]. The open never waits ([`CONFIG_OPEN_FLAGS`]), and only a
/// regular file is read.
pub(crate) fn read_present(file: &Path) -> Result<Option<String>, ConfigError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: one bounded reader owns selected INI config loading"
    )]
    let opened = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(CONFIG_OPEN_FLAGS)
        .open(file)
    {
        Ok(opened) => opened,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ConfigError::Unreadable(file.to_owned())),
    };
    let metadata = opened
        .metadata()
        .map_err(|_| ConfigError::Unreadable(file.to_owned()))?;
    if !metadata.file_type().is_file() || metadata.len() > CONFIG_MAX_BYTES {
        return Err(ConfigError::Unreadable(file.to_owned()));
    }
    let mut bytes = Vec::new();
    opened
        .take(CONFIG_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ConfigError::Unreadable(file.to_owned()))?;
    if u64::try_from(bytes.len()).unwrap_or(CONFIG_MAX_BYTES + 1) > CONFIG_MAX_BYTES {
        return Err(ConfigError::Unreadable(file.to_owned()));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| ConfigError::Unreadable(file.to_owned()))
}

/// The seat template ae seeds at `<state home>/orchestrator.config`.
pub(crate) const SEAT_TEMPLATE: &str =
    include_str!("../../contrib/aeorchestrator/orchestrator.config");

/// The sentence a current seat prompt carries and a stale one cannot: the
/// bound-owner-words rule for reserved items. A prompt without it also teaches
/// a relay form the core refuses.
pub(crate) const SEAT_PROMPT_MARKER: &str =
    "A reserved item requires bound owner words that approve the exact act for the target session.";

/// The sentence a seat prompt carries from charter version 2 on, when the
/// orchestrator seat became the owner's executor across the fleet.
pub(crate) const SEAT_CHARTER_MARKER: &str =
    "You are the owner's chief of staff across the ae fleet";

/// The sentence a seat prompt carries from charter version 3 on, when the
/// orchestrator seat also renames and ends other sessions in their bound forms.
pub(crate) const SEAT_CHARTER_3_MARKER: &str =
    "never end a session whose seats hold or wait for a build or test lane claim";

/// The sentence a seat prompt carries from charter version 4 on, when the
/// orchestrator seat may queue a reseat of itself ([`crate::reseat::request`]).
pub(crate) const SEAT_CHARTER_4_MARKER: &str =
    "queues a move of this seat to another model or account of the same tool";

/// The sentence a seat prompt carries from charter version 5 on, when the
/// orchestrator seat tags its replies by topic and reads the owner lines of
/// `ae web`.
pub(crate) const SEAT_CHARTER_5_MARKER: &str =
    "Begin every reply about one topic with that topic's `#<slug>`";

/// The sentence a seat prompt carries from charter version 6 on, when the
/// orchestrator seat keeps to the owner's essential goal and reads the owner's
/// standing rules (`OWNER STANDING RULES`, `RULES UPDATE`).
pub(crate) const SEAT_CHARTER_6_MARKER: &str =
    "Keep every instruction, answer and report on the owner's essential goal";

/// The sentence a seat prompt carries from charter version 7 on, when the
/// orchestrator seat keeps `progress:` and `running:` current in the record of
/// a moving topic and moves a seat of another session at a vendor usage limit.
pub(crate) const SEAT_CHARTER_7_MARKER: &str =
    "Keep `progress:` and `running:` current in the record of every `moving` topic";

/// The sentence a seat prompt carries from charter version 8 on, when the
/// orchestrator seat runs the pass an owner-configured wake turn names
/// (`[orchestrator_wake]`, [`crate::watchdog::schedwake`]).
pub(crate) const SEAT_CHARTER_8_MARKER: &str = "Run the pass the prompt names, then declare state.";

/// The sentence a seat prompt carries from charter version 9 on, when an
/// overview turn with a change block ([`crate::pulse`]) is a maintenance turn.
pub(crate) const SEAT_CHARTER_9_MARKER: &str = "A maintenance turn carries no owner authority.";

/// The charter version the seat template teaches. A running seat launched
/// with an older one gets one charter update turn from its watchdog.
pub(crate) const SEAT_CHARTER_VERSION: u32 = 9;

/// The charter version a seat context or prompt `text` teaches: the count of
/// the markers it carries in order, [`SEAT_CHARTER_MARKER`] (2),
/// [`SEAT_CHARTER_3_MARKER`] (3), [`SEAT_CHARTER_4_MARKER`] (4),
/// [`SEAT_CHARTER_5_MARKER`] (5), [`SEAT_CHARTER_6_MARKER`] (6),
/// [`SEAT_CHARTER_7_MARKER`] (7), [`SEAT_CHARTER_8_MARKER`] (8) and
/// [`SEAT_CHARTER_9_MARKER`] (9), from 1: a later
/// marker without an earlier one teaches nothing more.
#[must_use]
pub(crate) fn charter_version(text: &str) -> u32 {
    let markers = [
        SEAT_CHARTER_MARKER,
        SEAT_CHARTER_3_MARKER,
        SEAT_CHARTER_4_MARKER,
        SEAT_CHARTER_5_MARKER,
        SEAT_CHARTER_6_MARKER,
        SEAT_CHARTER_7_MARKER,
        SEAT_CHARTER_8_MARKER,
        SEAT_CHARTER_9_MARKER,
    ];
    let mut version = 1;
    for marker in markers {
        if !text.contains(marker) {
            break;
        }
        version += 1;
    }
    version
}

/// The name a seat config's refusals call it by.
const SEAT_CONFIG_NAME: &str = "orchestrator.config";

/// Every `prompt.instructions` row of `text` in file order, with the bytes it
/// covers: the rows a seat's launch reads, from the ONE walk
/// ([`text_entries`]) every launch reader uses.
fn prompt_rows(text: &str) -> Vec<TextEntry> {
    text_entries(Path::new(SEAT_CONFIG_NAME), text)
        .into_iter()
        .filter(|entry| entry.key == "prompt.instructions")
        .collect()
}

/// Whether the seat config `config` carries the current prompt: the
/// `prompt.instructions` a launch reads from it, the LAST row, teaches
/// [`SEAT_PROMPT_MARKER`], whatever else the owner added to it. A marker in a
/// comment, in another key or in an overridden row proves nothing.
#[must_use]
pub(crate) fn seat_prompt_is_current(config: &str) -> bool {
    prompt_rows(config)
        .pop()
        .is_some_and(|row| row.value.contains(SEAT_PROMPT_MARKER))
}

/// The charter version ([`charter_version`]) the seat config `config` teaches:
/// that of the `prompt.instructions` a launch reads from it, the LAST row, and
/// 1 when it has none. A marker in a comment, in another key or in an
/// overridden row proves nothing.
#[must_use]
pub(crate) fn seat_prompt_charter(config: &str) -> u32 {
    prompt_rows(config)
        .pop()
        .map_or(1, |row| charter_version(&row.value))
}

/// The `[prompt]` stanza of the seat config `config` as a launch reads it, from
/// the line after the header of the winning `prompt.instructions` row to the next
/// section header, with its trailing blank space dropped: a comment before the
/// row, an earlier row or any text after it is part of the stanza, so an owner's
/// edit of the prompt changes it and a blank line before the next section does
/// not. `None` when no row of the file is under a `[prompt]` header.
#[must_use]
pub(crate) fn seat_prompt_stanza(config: &str) -> Option<&str> {
    let winner = prompt_rows(config).pop()?;
    let stanza = config.get(prompt_stanza(config, &winner.span)?)?;
    Some(stanza.trim_end_matches(is_ini_space))
}

/// `config` with only its winning `prompt.instructions` row replaced by the
/// current template's, every other byte kept, later sections included. `None`
/// when the file has no such row.
#[must_use]
pub(crate) fn seat_prompt_replaced(config: &str) -> Option<String> {
    let winner = prompt_rows(config).pop()?;
    let current = prompt_rows(SEAT_TEMPLATE).pop()?;
    let new = SEAT_TEMPLATE.get(current.span)?;
    let (head, rest) = (
        config.get(..winner.span.start)?,
        config.get(winner.span.end..)?,
    );
    Some(format!("{head}{new}{rest}"))
}

/// How many backup names beside a seat config a repair or an upgrade tries.
const SEAT_BACKUP_NAMES: u32 = 99;

/// The first free name for a backup of the seat config at `path` that version
/// `version` makes: `<file>.pre-v<version>`, then `-2`, `-3` and on. A name is
/// taken by any node, a link or a directory included, so no backup is ever
/// overwritten. When every name is taken the last one comes back, and the
/// exclusive create or the repair's own guard refuses it.
#[must_use]
pub(crate) fn seat_backup_path(path: &Path, version: &str) -> PathBuf {
    let file = path.file_name().map_or_else(
        || SEAT_CONFIG_NAME.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let named = |n: u32| {
        path.with_file_name(match n {
            1 => format!("{file}.pre-v{version}"),
            _ => format!("{file}.pre-v{version}-{n}"),
        })
    };
    (1..=SEAT_BACKUP_NAMES)
        .map(named)
        .find(|candidate| {
            matches!(
                crate::store::source_presence(candidate),
                crate::store::SourcePresence::Absent
            )
        })
        .unwrap_or_else(|| named(SEAT_BACKUP_NAMES))
}

/// The one repair for a seat config whose prompt an upgrade cannot replace,
/// printed by the upgrade and by the relay refusal alike: move the file aside
/// to `backup` without overwriting anything, then restart the seat, whose
/// launch seeds the current template because the file is gone.
///
/// The default root's repair is one `sh -c` command. A name that exists in any
/// form (file, directory, link, dangling link) when the command looks stops it
/// before anything moves. `ln` without `-f` cannot overwrite a file, but a
/// directory that appears at the backup name between the check and the `ln`
/// takes the link as a member instead: nothing is overwritten and the backup
/// lands inside it. The stop and the start run only after the original is gone. `ae stop` exits 1 for a
/// seat that is stopped or was never started, so the two run in sequence and
/// the first one's exit decides nothing. A named instance's repair has no ae
/// command to print, because the one on the path starts the default root: it
/// names the instance and leaves the stop and start to that instance's own ae.
#[must_use]
pub(crate) fn seat_config_repair(path: &Path, backup: &Path, instance: Option<&str>) -> String {
    use crate::words::shell_quote;

    let (path, backup) = (
        shell_quote(&path.to_string_lossy()),
        shell_quote(&backup.to_string_lossy()),
    );
    let guard = "if [ -e \"$2\" ] || [ -L \"$2\" ]; then echo \"ae: $2 exists, nothing was moved\" >&2; exit 1; fi; ln \"$1\" \"$2\" && rm \"$1\"";
    match instance {
        None => format!(
            "move the file aside and restart the seat (ae stop says \"is not running\" for a \
             stopped seat, which is fine; ae orchestrator seeds the current template because the \
             file is gone, so re-apply your edits from the backup): \
             sh -c '{guard} && {{ ae stop orchestrator; ae orchestrator; }}' sh {path} {backup}"
        ),
        Some(name) => format!(
            "move the file aside, then stop and start the orchestrator seat of instance {name} \
             with that instance's own ae command (the launch seeds the current template because \
             the file is gone, so re-apply your edits from the backup): \
             sh -c '{guard}' sh {path} {backup}"
        ),
    }
}

/// [`seat_config_repair`] for a seat config path that is a directory. A
/// directory cannot be hard-linked aside, and `mv` into an occupied directory
/// name would use it as a container, so `mkdir` creates `backup` exclusively
/// (it fails for a name that exists in any form) and the directory moves INTO
/// that private one. The stop and the start follow as there, inside the `sh -c`
/// string so fish never parses the brace group, and a named instance again gets
/// no ae command to print.
#[must_use]
pub(crate) fn seat_config_directory_repair(
    path: &Path,
    backup: &Path,
    instance: Option<&str>,
) -> String {
    use crate::words::shell_quote;

    let (path, backup) = (
        shell_quote(&path.to_string_lossy()),
        shell_quote(&backup.to_string_lossy()),
    );
    match instance {
        None => format!(
            "move the directory into a new backup directory and restart the seat (ae stop says \
             \"is not running\" for a stopped seat, which is fine; ae orchestrator seeds the \
             current template because the path is free, so copy what you need from the backup): \
             sh -c 'mkdir \"$2\" && mv \"$1\" \"$2\"/ && {{ ae stop orchestrator; ae orchestrator; }}' \
             sh {path} {backup}"
        ),
        Some(name) => format!(
            "move the directory into a new backup directory, then stop and start the \
             orchestrator seat of instance {name} with that instance's own ae command (the launch \
             seeds the current template because the path is free, so copy what you need from the \
             backup): sh -c 'mkdir \"$2\" && mv \"$1\" \"$2\"/' sh {path} {backup}"
        ),
    }
}

/// The bytes of the `[prompt]` stanza the row at `row` sits in: from the line
/// after its header to the next genuine section header, or to the end of the
/// text. Sections are the ones [`text_entries`] reads, so a header-looking line
/// inside a `"""` block, or one the launch does not see, opens nothing; `None`
/// when the row is not under a `[prompt]` header.
fn prompt_stanza(text: &str, row: &std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let mut start = None;
    let mut found = None;
    for item in config_spans(Path::new(SEAT_CONFIG_NAME), text) {
        let Ok((item, span)) = item else { break };
        let header = match &item {
            ConfigLine::Plain(_, raw) => section_header(raw.trim_matches(is_ini_space)),
            _ => None,
        };
        if let Some(name) = header {
            if let Some(begin) = found {
                return Some(begin..span.start);
            }
            start = (name == BLOCK_SECTION).then_some(span.end);
            continue;
        }
        if span == *row {
            found = Some(start?);
        }
    }
    found.map(|begin| begin..text.len())
}

/// The persisted path of a nonstandard per-session config overlay.
pub(crate) const LOCAL_CONFIG_KEY: &str = "local_config";

/// Resolve a session's local config overlay.
///
/// A recorded nonstandard path wins. Sessions without that row keep the
/// historical `<origin>/.ae/config` lookup, selected only while it exists.
/// Either way the file is no overlay when it is the session's recorded global
/// config: from `$HOME` that lookup lands on the global file itself.
#[must_use]
pub(crate) fn local_overlay(meta_dir: &Path, origin: &str) -> Option<PathBuf> {
    let bytes = crate::meta::read_bytes(meta_dir).ok();
    local_overlay_in(bytes.as_deref(), origin)
}

/// [`local_overlay`] over meta `bytes` a caller already read, so the overlay
/// and every other fact it holds come from ONE read; `None` reads as no meta.
#[must_use]
pub(crate) fn local_overlay_in(bytes: Option<&[u8]>, origin: &str) -> Option<PathBuf> {
    let row = |key: &str| {
        bytes
            .map(|bytes| crate::lifecycle::meta_value(bytes, key))
            .unwrap_or_default()
    };
    let recorded = row(LOCAL_CONFIG_KEY);
    let local = if recorded.is_empty() {
        let local = Path::new(if origin.is_empty() { "." } else { origin })
            .join(".ae")
            .join("config");
        crate::lifecycle::path_exists(&local).then_some(local)?
    } else {
        PathBuf::from(recorded)
    };
    let global = row("config");
    (global.is_empty() || !crate::doors::same_path(&local, Path::new(&global))).then_some(local)
}

/// The config files a context render reads, in layering order: the recorded
/// session config, then the resolved local overlay. ONE owner for `_run` and
/// for `spawn`'s fold measure, which must render byte-identical context.
#[must_use]
pub(crate) fn ctx_config_files(global: Option<&Path>, local: Option<&Path>) -> Vec<PathBuf> {
    global
        .into_iter()
        .chain(local)
        .map(Path::to_path_buf)
        .collect()
}

/// The `[workspace]` values compact resolves.
#[derive(Debug)]
pub(crate) struct Workspace {
    pub(crate) main: Option<String>,
    pub(crate) workers: Option<String>,
    pub(crate) purge_agent_history: bool,
}

/// Read `[workspace].{main,workers,purge_agent_history}`, layering `local` over
/// `global` so the LAST file to set a key wins — matching `get_config`'s "last
/// match wins, local overrides global".
pub(crate) fn read_workspace(
    global: Option<&Path>,
    local: Option<&Path>,
) -> Result<Workspace, PathBuf> {
    let mut main = None;
    let mut workers = None;
    let mut purge = None;
    for file in [global, local].into_iter().flatten() {
        if apply_file(file, &mut main, &mut workers, &mut purge).is_err() {
            return Err(file.to_owned());
        }
    }
    Ok(Workspace {
        main,
        workers,
        purge_agent_history: matches!(purge.as_deref(), Some("true" | "1" | "yes" | "on")),
    })
}

/// Overlay one SELECTED config file's `[workspace]` keys onto the accumulators.
fn apply_file(
    file: &Path,
    main: &mut Option<String>,
    workers: &mut Option<String>,
    purge: &mut Option<String>,
) -> Result<(), ()> {
    let text = read_selected(file).map_err(|_| ())?;
    let mut section = String::new();
    for item in config_lines(file, &text) {
        let ConfigLine::Plain(_, raw) = item.map_err(|_| ())? else {
            continue;
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = section_header(line) {
            section = name;
            continue;
        }
        if section != "workspace" {
            continue;
        }
        if let Some((key, value)) = parse_entry(line) {
            match key {
                "main" => *main = Some(value),
                "workers" => *workers = Some(value),
                "purge_agent_history" => *purge = Some(value),
                _ => {}
            }
        }
    }
    Ok(())
}

/// A `[section]` header line → the section name.
pub(crate) fn section_header(line: &str) -> Option<String> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    if !inner.is_empty()
        && inner
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'-')
    {
        Some(inner.to_owned())
    } else {
        None
    }
}

/// A `key = value` line → `(key, value)`.
pub(crate) fn parse_entry(line: &str) -> Option<(&str, String)> {
    parse_entry_with(line, is_config_key)
}

/// [`parse_entry`] with the key grammar as a parameter: `[roster]` keys are
/// agent NAMES (digit-leading allowed), every other section keeps the
/// config-key grammar.
fn parse_entry_with(line: &str, key_ok: fn(&str) -> bool) -> Option<(&str, String)> {
    let eq = line.find('=')?;
    let key = line[..eq].trim_end();
    if !key_ok(key) {
        return None;
    }
    Some((key, entry_value(line)?))
}

/// The raw KEY a line claims: the text before its first `=`, trimmed — `None`
/// for a line with no `=` or a `#` comment (a commented-out `# old = x` claims
/// nothing).
fn key_claim(line: &str) -> Option<&str> {
    let eq = line.find('=')?;
    let key = line[..eq].trim_end();
    if key.starts_with('#') {
        None
    } else {
        Some(key)
    }
}

/// The VALUE half of a `key = value` line: a `"..."` keeps its inner bytes
/// verbatim; an unquoted value strips a trailing `#comment` then whitespace and
/// must be non-empty.
fn entry_value(line: &str) -> Option<String> {
    let eq = line.find('=')?;
    let rhs = line[eq + 1..].trim_start();
    // The line is already whole-line-trimmed, so a fully-quoted value ends at
    // the final byte.
    if let Some(rest) = rhs.strip_prefix('"')
        && let Some(inner) = rest.strip_suffix('"')
    {
        return Some(inner.to_owned());
    }
    let val = match rhs.find('#') {
        Some(hash) => &rhs[..hash],
        None => rhs,
    };
    let val = val.trim_end();
    if val.is_empty() {
        return None;
    }
    Some(val.to_owned())
}

/// The key grammar `^[a-zA-Z_][a-zA-Z0-9_-]*`.
pub(crate) fn is_config_key(s: &str) -> bool {
    let mut bytes = s.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One logical line of INI text, with a `[prompt] instructions = """` or
/// `[prompt] spawn_instructions = """` block already resolved to its value.
#[derive(Debug)]
pub(crate) enum ConfigLine<'a> {
    /// A line that is not a block: its 1-based number and its raw text.
    Plain(usize, &'a str),
    /// A resolved `instructions` block: the verbatim value (the newline after
    /// the opener dropped, inner newlines kept, no trailing newline).
    Instructions(String),
    /// A resolved `spawn_instructions` block, resolved the same way.
    SpawnInstructions(String),
}

/// The two keys that accept a `"""` block, spelled `prompt.instructions` and
/// `prompt.spawn_instructions`.
const BLOCK_SECTION: &str = "prompt";
const BLOCK_KEY: &str = "instructions";
const SPAWN_BLOCK_KEY: &str = "spawn_instructions";

/// The `key = """` opener: a config key whose whole value is exactly three
/// double quotes.
fn block_opener(line: &str) -> Option<&str> {
    let eq = line.find('=')?;
    let key = line[..eq].trim();
    if !is_config_key(key) || line[eq + 1..].trim() != "\"\"\"" {
        return None;
    }
    Some(key)
}

/// The closing line: exactly `"""`, trailing whitespace tolerated. A raw line
/// that is exactly `"""` therefore CANNOT appear inside a block — there is no
/// escape — which is why no leading whitespace is tolerated either.
fn block_closer(line: &str) -> bool {
    line.trim_end() == "\"\"\""
}

/// Walk one selected config file line by line, resolving `"""` blocks.
///
/// The block is the ONE extension to the line reader, accepted for
/// `prompt.instructions` and `prompt.spawn_instructions` alone. Every reader
/// of a selected INI file routes through this iterator, so a block body is
/// never parsed as keys, sections or comments and the opener on any other key
/// is refused once, at the parser.
pub(crate) fn config_lines<'a>(
    file: &'a Path,
    text: &'a str,
) -> impl Iterator<Item = Result<ConfigLine<'a>, ConfigError>> + 'a {
    config_spans(file, text).map(|item| item.map(|(line, _)| line))
}

/// [`config_lines`] with the bytes each logical line covers in `text`: the one
/// line of a plain row, the opener through the closer of a `"""` block. The
/// ranges are of the text as given, line terminators included.
pub(crate) fn config_spans<'a>(
    file: &'a Path,
    text: &'a str,
) -> impl Iterator<Item = Result<(ConfigLine<'a>, std::ops::Range<usize>), ConfigError>> + 'a {
    ConfigLines {
        file,
        pieces: text.split_inclusive('\n'),
        at: 0,
        line: 0,
        section: String::new(),
    }
}

struct ConfigLines<'a> {
    file: &'a Path,
    pieces: std::str::SplitInclusive<'a, char>,
    /// The byte offset the next line starts at.
    at: usize,
    line: usize,
    section: String,
}

impl<'a> ConfigLines<'a> {
    /// The next line, as `str::lines` would cut it, and where it starts.
    fn next_line(&mut self) -> Option<(&'a str, usize)> {
        let piece = self.pieces.next()?;
        let start = self.at;
        self.at += piece.len();
        let line = match piece.strip_suffix('\n') {
            Some(line) => line.strip_suffix('\r').unwrap_or(line),
            None => piece,
        };
        Some((line, start))
    }
}

impl<'a> Iterator for ConfigLines<'a> {
    type Item = Result<(ConfigLine<'a>, std::ops::Range<usize>), ConfigError>;

    fn next(&mut self) -> Option<Self::Item> {
        let (raw, start) = self.next_line()?;
        self.line += 1;
        let trimmed = raw.trim();
        if let Some(name) = section_header(trimmed) {
            self.section = name;
            return Some(Ok((ConfigLine::Plain(self.line, raw), start..self.at)));
        }
        // A wake row is one line of its own grammar: a row that looks like a
        // block opener stays a plain line that grammar refuses alone.
        let Some(key) =
            block_opener(trimmed).filter(|_| self.section != crate::watchdog::schedwake::SECTION)
        else {
            return Some(Ok((ConfigLine::Plain(self.line, raw), start..self.at)));
        };
        let finish: fn(String) -> ConfigLine<'a> = match (self.section.as_str(), key) {
            (BLOCK_SECTION, BLOCK_KEY) => ConfigLine::Instructions,
            (BLOCK_SECTION, SPAWN_BLOCK_KEY) => ConfigLine::SpawnInstructions,
            _ => {
                let key = if self.section.is_empty() {
                    key.to_owned()
                } else {
                    format!("{}.{key}", self.section)
                };
                return Some(Err(ConfigError::InstructionBlock {
                    file: self.file.to_owned(),
                    key,
                    line: self.line,
                }));
            }
        };
        let opening = self.line;
        let mut value = String::new();
        let mut first = true;
        loop {
            let Some((inner, _)) = self.next_line() else {
                return Some(Err(ConfigError::UnterminatedInstructionBlock {
                    file: self.file.to_owned(),
                    line: opening,
                }));
            };
            self.line += 1;
            if block_closer(inner) {
                return Some(Ok((finish(value), start..self.at)));
            }
            if !first {
                value.push('\n');
            }
            value.push_str(inner);
            first = false;
        }
    }
}

/// The ASCII whitespace `[[:space:]]` names in the C locale — what the config
/// parser trims from both ends of every line.
pub(crate) fn is_ini_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// A `key = value` line → `(key, value)`, in two arms: a fully `"`-quoted value keeps its inner bytes verbatim
/// (a `#` inside included); anything else is cut at its first `#` and then
/// right-trimmed, and may legitimately end up EMPTY — `k = # note` prints
/// `section.k=`.
pub(crate) fn config_entry(line: &str) -> Option<(&str, String)> {
    let mut chars = line.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut end = line.len();
    for (at, ch) in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            end = at;
            break;
        }
    }
    let key = &line[..end];
    let rest = line[end..].trim_start_matches(' ');
    let rest = rest.strip_prefix('=')?.trim_start_matches(' ');
    if let Some(inner) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        return Some((key, inner.to_owned()));
    }
    if rest.is_empty() {
        return None;
    }
    let cut = rest.split('#').next().unwrap_or(rest);
    Some((key, cut.trim_end_matches(is_ini_space).to_owned()))
}

/// One `<section>.<key>` row of a config text as a launch reads it: the key,
/// the value and the bytes of `text` it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextEntry {
    pub(crate) key: String,
    pub(crate) value: String,
    pub(crate) span: std::ops::Range<usize>,
}

/// Whether the last line of `text` closes a `"""` block, newline or none.
fn final_line_closes_a_block(text: &str) -> bool {
    text.rsplit('\n').next().is_some_and(block_closer)
}

/// Every `<section>.<key>=<value>` of one config file's text, in file order:
/// the ONE walk behind the profile inventory, the quota and context reads and
/// the seat prompt proof. [`config_spans`] consumes the lines, so a `"""` body
/// is never read as keys, sections or comments; a plain row's section is the
/// last header seen by the ASCII-space trim of [`is_ini_space`], and a block is
/// `prompt.instructions` or `prompt.spawn_instructions`. The frozen reader
/// drops a final line with no closing newline, except a block closer, which
/// the identity reader does see at EOF. A refused line ends the walk, with the
/// rows before it kept.
pub(crate) fn text_entries(file: &Path, text: &str) -> Vec<TextEntry> {
    let complete = if text.ends_with('\n') || final_line_closes_a_block(text) {
        text
    } else {
        text.get(..text.rfind('\n').map_or(0, |at| at + 1))
            .unwrap_or_default()
    };
    let mut entries = Vec::new();
    let mut section = String::new();
    for item in config_spans(file, complete) {
        let Ok((item, span)) = item else { break };
        let (key, value) = match item {
            ConfigLine::Instructions(value) => ("prompt.instructions".to_owned(), value),
            ConfigLine::SpawnInstructions(value) => ("prompt.spawn_instructions".to_owned(), value),
            ConfigLine::Plain(_, line) => {
                let line = line.trim_matches(is_ini_space);
                if line.is_empty() {
                    continue;
                }
                if let Some(name) = section_header(line) {
                    section = name;
                    continue;
                }
                let Some((key, value)) = config_entry(line) else {
                    continue;
                };
                (format!("{section}.{key}"), value)
            }
        };
        entries.push(TextEntry { key, value, span });
    }
    entries
}

/// The session-name grammar, echoed verbatim in the refusal.
pub(crate) const SESSION_NAME_GRAMMAR: &str = "^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$";

/// Whether `name` is a legal session name.
pub(crate) fn is_session_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if name.len() > 128 {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The agent-name grammar, spelled as a refusal prints it.
pub const AGENT_NAME_GRAMMAR: &str = "^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$";

/// Whether `name` is an agent name: a letter or digit, then up to 63 of
/// letters, digits, `_` or `-`.
#[must_use]
pub fn is_agent_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.len() <= 64 && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Journal actors ae owns. Reserve only when creating seats: older records
/// remain valid agent names for every reader and helper.
#[must_use]
pub fn is_reserved_actor(name: &str) -> bool {
    matches!(name, "ae" | "human" | "watchdog")
}

/// Whether `label` may ride the `@ae_agents` client cell: a letter or digit,
/// then up to 31 of letters, digits, `_` or `-`.
///
/// Agent-shaped like the `[clients]` labels it carries, but capped at 32
/// cells: a roster fact is 4 KiB for 64 seats, so a longer operator label
/// falls back to the seat's binary name. The legacy adapter tokens stay
/// accepted beside this at both ends, never here.
#[must_use]
pub fn is_client_label(label: &str) -> bool {
    let mut bytes = label.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    label.len() <= 32 && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether quota awareness is ON for a raw `[workspace] quota` value.
///
/// Absent (empty) means ON — exactly today's behaviour. Same on/off grammar
/// as `theme`, `icons` and `motion` (`theme::wanted`), so `off`/`false`/`no`/
/// `0`/`none`/`ascii` are OFF and everything else is ON.
///
/// ONE predicate owns "is quota awareness on": every surface — launch pinning,
/// injected documents, watchdog advisories/throttle, settings menu — calls
/// this, never a copied bool or a second spelling of the grammar. `quota = off`
/// WINS over `quota_every_secs`: a cadence is meaningless when the feature is
/// off, and the watchdog enforces that.
#[must_use]
pub fn quota_aware(raw: &str) -> bool {
    crate::theme::wanted(raw)
}

/// Resolve quota awareness from its two sources: the pinned meta row wins; an
/// absent or unreadable pin falls back to the LIVE CONFIG; an absent or
/// unreadable config falls back to ON.
///
/// ONE resolver owns this precedence and every surface uses it — documents,
/// settings, watchdog — so a pre-knob session (no pin) with `quota = off` in
/// config is uniformly unaware everywhere instead of half-aware. The pin
/// exists so a RUNNING session does not change under itself; a session with
/// no pin has nothing to hold still, so the live config is the only way the
/// setting can be honoured at all, and ON stays the fail-safe.
#[must_use]
pub fn resolve_quota_aware(pinned: Option<&str>, configured: Option<&str>) -> bool {
    if let Some(raw) = pinned.filter(|value| !value.is_empty()) {
        return quota_aware(raw);
    }
    if let Some(raw) = configured.filter(|value| !value.is_empty()) {
        return quota_aware(raw);
    }
    true
}

/// One configured CLI instance that profiles may build on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The executable word, preserving operator-authored quoting.
    pub executable: String,
    /// The optional config-home path, preserving its launch-time expansion.
    pub config_home: Option<String>,
    /// Manual window resets the operator declares are in hand for this client
    /// scope. A vendor reports none, so ae can only be told; `None` means the
    /// operator said nothing and no extra headroom may be derived.
    pub manual_resets: Option<ManualResets>,
    /// Why a declared `manual_resets=` was ignored, for one visible note.
    pub manual_resets_note: Option<String>,
    /// The harness selected by the executable basename.
    pub tool: crate::tool::ToolKind,
}

/// A profile command after its optional client label has been expanded once.
/// The private field prevents resolved snapshots from re-entering expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCommand {
    text: String,
    client_label: Option<String>,
}

impl ResolvedCommand {
    /// The command text consumed by launch-command validators and builders.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The `[clients]` label expanded by this resolution, if any.
    #[must_use]
    pub(crate) fn client_label(&self) -> Option<&str> {
        self.client_label.as_deref()
    }

    /// The same resolution with its command text replaced, keeping the
    /// client label `_run` already proved.
    #[must_use]
    pub(crate) fn with_text(&self, text: String) -> Self {
        Self {
            text,
            client_label: self.client_label.clone(),
        }
    }

    /// Consume the typed command into its transport representation.
    #[must_use]
    pub fn into_string(self) -> String {
        self.text
    }
}

/// A profile resolved with its launch client replaced by an explicit label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideCommand {
    /// The substituted command, carrying the override label.
    pub command: ResolvedCommand,
    /// The binary the profile resolves to WITHOUT the override — the harness
    /// the adapter gate compares the override against. Resolved, path
    /// stripped, `env` prefix peeled: the same word the pane would run.
    pub original_binary: String,
    /// The `[clients]` label that resolution expanded, if the profile named
    /// one — the refusal's other value.
    pub original_client: Option<String>,
}

/// Why a `profile@client` selection could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverrideError {
    /// The profile names nothing under `[profiles]`.
    UnknownProfile,
    /// The client names nothing under `[clients]`.
    UnknownClient,
    /// The raw profile command is not one simple command (the lexer's `why`).
    ProfileNotSimple(String),
    /// The expansion refused: `ClientHome` or `ClientEnvConflict`.
    Refused(ConfigError),
}

/// The identity v2 config: `[clients]`, `[profiles]`, `[roster]`,
/// `[effort_floor]`, and the two workspace seat keys.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdentityConfig {
    /// `[clients] <label> = <executable> [config_home=<path>]`.
    pub clients: Vec<(String, Client)>,
    /// `[profiles] <profile> = <launch command>` — the reusable inventory.
    pub profiles: Vec<(String, String)>,
    /// `[roster] <name> = <profile>` — the agents promised to launch.
    pub roster: Vec<(String, String)>,
    /// `[effort_floor] "<model flag value>" = "<level>"`, both raw: the key
    /// without its quotes, the value as written. Only `effort` reads a level.
    pub effort_floor: Vec<(String, String)>,
    /// `[fast] <name> = on|off`: the codex service tier a roster launch
    /// records for the seat of that name (`tier.<slot>`), validated at read.
    pub fast: Vec<(String, crate::meta::Tier)>,
    /// `[workspace] main`, raw.
    pub main: Option<String>,
    /// `[workspace] workers`, raw (comma-separated).
    pub workers: Option<String>,
}

impl IdentityConfig {
    /// The raw launch command bound to `profile`, if defined.
    #[must_use]
    pub fn profile(&self, profile: &str) -> Option<&str> {
        self.profiles
            .iter()
            .find(|(key, _)| key == profile)
            .map(|(_, cmd)| cmd.as_str())
    }

    /// The configured CLI instance bound to `label`, if defined.
    #[must_use]
    pub fn client(&self, label: &str) -> Option<&Client> {
        self.clients
            .iter()
            .find(|(key, _)| key == label)
            .map(|(_, client)| client)
    }

    /// Resolve the profile's client label exactly once.
    ///
    /// # Errors
    ///
    /// A `$HOME`-rooted client path when `home` is unavailable or not absolute.
    pub fn command(
        &self,
        profile: &str,
        home: Option<&Path>,
    ) -> Result<Option<ResolvedCommand>, ConfigError> {
        let Some(raw) = self.profile(profile) else {
            return Ok(None);
        };
        let Ok(parsed) = crate::launch_cmd::lex_simple_command(raw) else {
            return Ok(Some(ResolvedCommand {
                text: raw.to_owned(),
                client_label: None,
            }));
        };
        let binary = crate::launch_cmd::launch_binary(&parsed);
        if binary.word.contains('/') {
            return Ok(Some(ResolvedCommand {
                text: raw.to_owned(),
                client_label: None,
            }));
        }
        let Some(client) = self.client(binary.word) else {
            return Ok(Some(ResolvedCommand {
                text: raw.to_owned(),
                client_label: None,
            }));
        };
        let client_label = binary.word.to_owned();
        let replacement = client_replacement(Some(profile), binary.word, client, home)?;
        let mut command = String::with_capacity(raw.len() + replacement.len());
        command.push_str(&raw[..binary.span.0]);
        command.push_str(&replacement);
        command.push_str(&raw[binary.span.1..]);
        Ok(Some(ResolvedCommand {
            text: command,
            client_label: Some(client_label),
        }))
    }

    /// Which `[clients]` row `profile`'s launch word names, without expanding it.
    ///
    /// Display-only: the roster's client cell needs the LABEL, never the
    /// expansion, so unlike [`Self::command`] this asks for no home and fails
    /// on nothing. It mirrors `command`'s lookup half, pinned to agreement
    /// beside it wherever the expansion succeeds.
    pub(crate) fn profile_client_label(&self, profile: &str) -> Option<String> {
        let raw = self.profile(profile)?;
        let parsed = crate::launch_cmd::lex_simple_command(raw).ok()?;
        let binary = crate::launch_cmd::launch_binary(&parsed);
        if binary.word.contains('/') {
            return None;
        }
        self.client(binary.word).map(|_| binary.word.to_owned())
    }

    /// Resolve a `[clients]` row on its own, for the case where NO profile
    /// names it.
    ///
    /// The resolved text is the client's expansion ALONE — its optional
    /// config-home assignment and its executable, nothing more. This is not a
    /// profile command and carries no profile arguments, because no profile
    /// supplied any. `client_label` is the row's own label.
    ///
    /// # Errors
    ///
    /// A `$HOME`-rooted client path when `home` is unavailable or not absolute.
    pub(crate) fn client_command(
        &self,
        label: &str,
        home: Option<&Path>,
    ) -> Result<Option<ResolvedCommand>, ConfigError> {
        let Some(client) = self.client(label) else {
            return Ok(None);
        };
        Ok(Some(ResolvedCommand {
            text: client_replacement(None, label, client, home)?,
            client_label: Some(label.to_owned()),
        }))
    }

    /// Resolve `profile` with its launch client REPLACED by `client_label` —
    /// the `profile@client` seat selection, honored at launch only.
    ///
    /// The substitution is at the raw profile's validated binary span, through
    /// the same one-shot expansion [`Self::command`] uses: the override
    /// client's executable and config-home assignment replace the profile's
    /// own launch word, and the profile's prefix, flags and arguments are
    /// untouched. The adapter gate (same known harness on both sides) is the
    /// caller's: this returns both binaries' facts, it never judges them.
    ///
    /// # Errors
    ///
    /// [`OverrideError`]: the profile or the client is not configured, the
    /// profile command is not one simple command, or the expansion refused
    /// (`ClientHome`, `ClientEnvConflict`).
    pub fn command_with_client(
        &self,
        profile: &str,
        client_label: &str,
        home: Option<&Path>,
    ) -> Result<OverrideCommand, OverrideError> {
        let raw = self.profile(profile).ok_or(OverrideError::UnknownProfile)?;
        let client = self
            .client(client_label)
            .ok_or(OverrideError::UnknownClient)?;
        let raw_parsed = crate::launch_cmd::lex_simple_command(raw)
            .map_err(|why| OverrideError::ProfileNotSimple(why.to_string()))?;
        // The same fight the whole-config validation refuses: a profile whose
        // own prefix sets the account variable cannot take a client that sets
        // it too. The pair is not in the config, so the launch-time resolver
        // re-takes the check for exactly this pair.
        if client.config_home.is_some()
            && let Some(variable) = client.tool.adapter().config_home_env
            && crate::launch_cmd::prefix_mentions(&raw_parsed, variable)
        {
            return Err(OverrideError::Refused(ConfigError::ClientEnvConflict {
                profile: profile.to_owned(),
                client: client_label.to_owned(),
                variable: variable.to_owned(),
            }));
        }
        let binary = crate::launch_cmd::launch_binary(&raw_parsed);
        let replacement = client_replacement(Some(profile), client_label, client, home)
            .map_err(OverrideError::Refused)?;
        let mut text = String::with_capacity(raw.len() + replacement.len());
        text.push_str(&raw[..binary.span.0]);
        text.push_str(&replacement);
        text.push_str(&raw[binary.span.1..]);
        // The profile's OWN default client is never expanded here: the
        // adapter gate needs only its label and its executable word, and a
        // full expansion would let a broken default refuse an override to a
        // healthy client while naming the wrong one. The lookup mirrors
        // `command`'s — a path-pinned or clientless word keeps the raw parse.
        let (original_binary, original_client) = if binary.word.contains('/') {
            (raw_parsed.binary.clone(), None)
        } else {
            match self.client(binary.word) {
                Some(default) => {
                    let parsed = crate::launch_cmd::lex_simple_command(&default.executable)
                        .map_err(|why| OverrideError::ProfileNotSimple(why.to_string()))?;
                    (parsed.binary, Some(binary.word.to_owned()))
                }
                None => (raw_parsed.binary.clone(), None),
            }
        };
        Ok(OverrideCommand {
            command: ResolvedCommand {
                text,
                client_label: Some(client_label.to_owned()),
            },
            original_binary,
            original_client,
        })
    }

    /// Type a command snapshot already resolved by [`Self::command`].
    #[must_use]
    pub(crate) fn resolved_snapshot(command: &str) -> ResolvedCommand {
        ResolvedCommand {
            text: command.to_owned(),
            client_label: None,
        }
    }

    /// The tier `[fast]` records for the seat named `name`, if any.
    #[must_use]
    pub fn fast(&self, name: &str) -> Option<crate::meta::Tier> {
        self.fast
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, tier)| *tier)
    }

    /// The profile `name` is bound to in `[roster]`, if any.
    #[must_use]
    pub fn roster_profile(&self, name: &str) -> Option<&str> {
        self.roster
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, profile)| profile.as_str())
    }
}

/// Why a config could not be READ as identity v2 — each refuses the whole read
/// before any plan is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A SELECTED file that cannot be read or decoded (never treated as empty).
    Unreadable(PathBuf),
    /// One file names one identity key twice.
    DuplicateKey {
        /// The file.
        file: PathBuf,
        /// `profiles`, `roster` or `workspace`.
        section: String,
        /// The key as written.
        key: String,
        /// 1-based line of the repeat.
        line: usize,
    },
    /// The file still carries an `[agents]` section: the v1 shape, which has no
    /// v2 meaning and would leave the operator's intent split across two
    /// vocabularies.
    LegacyAgents {
        /// The file.
        file: PathBuf,
        /// 1-based line of the header.
        line: usize,
    },
    /// A `[roster]` key that is not an agent name.
    RosterKey {
        /// The file.
        file: PathBuf,
        /// The key as written.
        key: String,
        /// 1-based line.
        line: usize,
    },
    /// A `[fast]` row whose key is not an agent name or whose value is not
    /// `on` or `off`.
    FastEntry {
        /// The file.
        file: PathBuf,
        /// The key as written.
        key: String,
        /// 1-based line.
        line: usize,
    },
    /// A `[clients]` label outside the agent-name grammar.
    ClientKey {
        /// The file.
        file: PathBuf,
        /// The label as written.
        key: String,
        /// 1-based line.
        line: usize,
    },
    /// A `[clients]` value outside the client grammar.
    ClientEntry {
        /// The file.
        file: PathBuf,
        /// The client label.
        client: String,
        /// 1-based line.
        line: usize,
        /// The specific refusal.
        reason: String,
    },
    /// A profile and its selected client both set the client's account variable.
    ClientEnvConflict {
        /// The profile key.
        profile: String,
        /// The client label.
        client: String,
        /// The conflicting variable.
        variable: String,
    },
    /// A `$HOME`-rooted client path could not be resolved.
    ClientHome {
        /// The profile key being resolved, or `None` when the `[clients]` row
        /// was read on its own and no profile names it.
        profile: Option<String>,
        /// The client label.
        client: String,
        /// The specific refusal.
        reason: String,
    },
    /// A `"""` block on a key that cannot carry one.
    InstructionBlock {
        /// The file.
        file: PathBuf,
        /// `<section>.<key>`, or `<key>` outside a section.
        key: String,
        /// 1-based line of the opener.
        line: usize,
    },
    /// A `"""` block that never closed.
    UnterminatedInstructionBlock {
        /// The file.
        file: PathBuf,
        /// 1-based line of the opener.
        line: usize,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(path) => {
                write!(f, "Error: config {} cannot be read.", path.display())
            }
            Self::DuplicateKey {
                file,
                section,
                key,
                line,
            } => write!(
                f,
                "Error: {}:{line}: duplicate key '{key}' in [{section}] — a v2 config names each key once per file.",
                file.display()
            ),
            Self::LegacyAgents { file, line } => write!(
                f,
                "Error: {}:{line}: [agents] is not a v2 section — move each alias to [profiles] and bind agent names to profiles in [roster].",
                file.display()
            ),
            Self::RosterKey { file, key, line } => write!(
                f,
                "Error: {}:{line}: invalid agent name '{key}' in [roster]. Names must match {AGENT_NAME_GRAMMAR}.",
                file.display()
            ),
            Self::FastEntry { file, key, line } => write!(
                f,
                "Error: {}:{line}: invalid [fast] row '{key}' — write <agent name> = on or <agent name> = off (names must match {AGENT_NAME_GRAMMAR}).",
                file.display()
            ),
            Self::ClientKey { file, key, line } => write!(
                f,
                "Error: {}:{line}: invalid client label '{key}' in [clients]. Labels must match {AGENT_NAME_GRAMMAR}.",
                file.display()
            ),
            Self::ClientEntry {
                file,
                client,
                line,
                reason,
            } => write!(
                f,
                "Error: {}:{line}: invalid [clients] entry '{client}': {reason}",
                file.display()
            ),
            Self::ClientEnvConflict {
                profile,
                client,
                variable,
            } => write!(
                f,
                "Error: [profiles] {profile}: both profile and client '{client}' set {variable}."
            ),
            Self::ClientHome {
                profile: Some(profile),
                client,
                reason,
            } => write!(
                f,
                "Error: [profiles] {profile} via client '{client}': {reason}"
            ),
            Self::ClientHome {
                profile: None,
                client,
                reason,
            } => write!(f, "Error: [clients] {client}: {reason}"),
            Self::InstructionBlock { file, key, line } => write!(
                f,
                "Error: {}:{line}: '{key}' cannot carry a \"\"\" block — prompt.instructions and prompt.spawn_instructions are the only keys that accept one.",
                file.display()
            ),
            Self::UnterminatedInstructionBlock { file, line } => write!(
                f,
                "Error: {}:{line}: unterminated \"\"\" block — close it with a line that is exactly \"\"\".",
                file.display()
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Read the identity v2 config, layering `local` over `global` key by key —
/// a later file's value replaces an earlier file's for the same key, in the
/// same section; keys the later file does not name survive.
///
/// # Errors
///
/// [`ConfigError`] — a selected file that cannot be read, a same-file
/// duplicate identity key, a surviving `[agents]` section, or a `[roster]` key
/// outside the agent-name grammar. Absence is `None`, never an error.
pub fn read_identity(
    global: Option<&Path>,
    local: Option<&Path>,
) -> Result<IdentityConfig, ConfigError> {
    let mut cfg = IdentityConfig::default();
    for file in [global, local].into_iter().flatten() {
        overlay_identity(file, &mut cfg)?;
    }
    validate_client_conflicts(&cfg)?;
    Ok(cfg)
}

/// Parse one in-memory identity v2 config.
///
/// This is the pure parser behind [`read_identity`], exposed so hostile config
/// text can be exercised without putting a filesystem door in the fuzz loop.
///
/// # Errors
///
/// [`ConfigError`] — an invalid identity row or duplicate key. Diagnostics use
/// `<config>` as the source path because this input has no file.
pub fn parse_identity(text: &str) -> Result<IdentityConfig, ConfigError> {
    let mut cfg = IdentityConfig::default();
    overlay_identity_text(Path::new("<config>"), text, &mut cfg)?;
    Ok(cfg)
}

/// Parse one identity v2 config from text already read, naming `file` in a
/// diagnostic: [`read_identity`] over a single global file whose text the
/// caller holds, so a second reader of the same file can use the same bytes.
///
/// # Errors
///
/// The same errors as [`read_identity`] for a file with this text.
pub fn parse_identity_in(file: &Path, text: &str) -> Result<IdentityConfig, ConfigError> {
    parse_identity_layers(&[(file, text)])
}

/// [`read_identity`] over texts already read, the global one first: each later
/// text layers over the earlier ones key by key.
pub(crate) fn parse_identity_layers(
    layers: &[(&Path, &str)],
) -> Result<IdentityConfig, ConfigError> {
    let mut cfg = IdentityConfig::default();
    for (file, text) in layers {
        overlay_identity_text(file, text, &mut cfg)?;
    }
    validate_client_conflicts(&cfg)?;
    Ok(cfg)
}

/// Read identity like [`read_identity`], but parse `global_default` when the
/// selected global file does not exist yet. A first launch uses this to
/// validate against the exact config text it will seed after preflight.
///
/// # Errors
///
/// The same errors as [`read_identity`]. An existing but unreadable global
/// file is still refused; only `NotFound` selects the in-memory default.
pub fn read_identity_with_global_default(
    global: Option<&Path>,
    local: Option<&Path>,
    global_default: &str,
) -> Result<IdentityConfig, ConfigError> {
    let mut cfg = IdentityConfig::default();
    if let Some(file) = global {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: reads the selected INI config or uses the exact first-run snapshot — see clippy.toml"
        )]
        match std::fs::read_to_string(file) {
            Ok(text) => overlay_identity_text(file, &text, &mut cfg)?,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
                overlay_identity_text(file, global_default, &mut cfg)?;
            }
            Err(_) => return Err(ConfigError::Unreadable(file.to_owned())),
        }
    }
    if let Some(file) = local {
        overlay_identity(file, &mut cfg)?;
    }
    validate_client_conflicts(&cfg)?;
    Ok(cfg)
}

/// The six identity sections.
const IDENTITY_SECTIONS: [&str; 6] = [
    "clients",
    "profiles",
    "roster",
    "effort_floor",
    "fast",
    "workspace",
];

fn overlay_identity(file: &Path, cfg: &mut IdentityConfig) -> Result<(), ConfigError> {
    let text = read_selected(file)?;
    overlay_identity_text(file, &text, cfg)
}

fn overlay_identity_text(
    file: &Path,
    text: &str,
    cfg: &mut IdentityConfig,
) -> Result<(), ConfigError> {
    let mut section = String::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    for item in config_lines(file, text) {
        let ConfigLine::Plain(line, raw) = item? else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(name) = section_header(trimmed) {
            section = identity_section(file, line, name)?;
            continue;
        }
        // The raw KEY CLAIM first, before any value parse, so a key named
        // twice refuses even when one claim carries no value.
        let Some(key) = identity_key_claim(file, &section, line, trimmed)? else {
            continue;
        };
        claim_once(file, &mut seen, &section, key, line)?;
        // Now the VALUE.
        let Some(value) = entry_value(trimmed) else {
            continue;
        };
        apply_identity_value(file, cfg, &section, key, line, value)?;
    }
    Ok(())
}

/// Record one key claim in `seen`, refusing a key this file already claimed
/// in the same section.
fn claim_once(
    file: &Path,
    seen: &mut Vec<(String, String)>,
    section: &str,
    key: &str,
    line: usize,
) -> Result<(), ConfigError> {
    if seen.iter().any(|(s, k)| s == section && k == key) {
        return Err(ConfigError::DuplicateKey {
            file: file.to_owned(),
            section: section.to_owned(),
            key: key.to_owned(),
            line,
        });
    }
    seen.push((section.to_owned(), key.to_owned()));
    Ok(())
}

/// Write one claimed value into `cfg`: a `[clients]` value must parse as a
/// client; `[profiles]`, `[roster]` and `[effort_floor]` replace in place or append; a
/// `[workspace]` value sets `main` or `workers`.
fn apply_identity_value(
    file: &Path,
    cfg: &mut IdentityConfig,
    section: &str,
    key: &str,
    line: usize,
    value: String,
) -> Result<(), ConfigError> {
    match section {
        "clients" => {
            let client = parse_client(file, key, line, &value)?;
            upsert_client(&mut cfg.clients, key, client);
        }
        "profiles" => upsert(&mut cfg.profiles, key, value),
        "roster" => upsert(&mut cfg.roster, key, value),
        "effort_floor" => upsert(&mut cfg.effort_floor, key, value),
        "fast" => {
            let tier = match value.as_str() {
                "on" => crate::meta::Tier::Fast,
                "off" => crate::meta::Tier::Standard,
                _ => {
                    return Err(ConfigError::FastEntry {
                        file: file.to_owned(),
                        key: key.to_owned(),
                        line,
                    });
                }
            };
            upsert(&mut cfg.fast, key, tier);
        }
        _ => {
            if key == "main" {
                cfg.main = Some(value);
            } else {
                cfg.workers = Some(value);
            }
        }
    }
    Ok(())
}

/// The section a header opens: any name but `agents`, the v1 section, which
/// refuses wherever it appears.
fn identity_section(file: &Path, line: usize, name: String) -> Result<String, ConfigError> {
    if name == "agents" {
        return Err(ConfigError::LegacyAgents {
            file: file.to_owned(),
            line,
        });
    }
    Ok(name)
}

/// The identity key a line claims in `section`. `Ok(None)` contributes
/// nothing: a section outside the identity set, a line without a key claim
/// (comments excluded), a `[profiles]` key outside the config-key grammar, an
/// `[effort_floor]` key that is empty once its quotes are gone, or a
/// `[workspace]` key other than `main` and `workers`. An `[effort_floor]` key
/// is claimed without its quotes. A `[roster]` or `[clients]` label outside
/// the agent grammar, or the `[clients]` label `env`, refuses.
fn identity_key_claim<'a>(
    file: &Path,
    section: &str,
    line: usize,
    trimmed: &'a str,
) -> Result<Option<&'a str>, ConfigError> {
    if !IDENTITY_SECTIONS.contains(&section) {
        return Ok(None);
    }
    let Some(key) = key_claim(trimmed) else {
        return Ok(None);
    };
    if section == "effort_floor" {
        let key = key
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(key);
        return Ok((!key.is_empty()).then_some(key));
    }
    let claims = match section {
        "roster" | "clients" => {
            if let Some(refusal) = label_refusal(file, section, line, key) {
                return Err(refusal);
            }
            true
        }
        "fast" => {
            if !is_agent_name(key) {
                return Err(ConfigError::FastEntry {
                    file: file.to_owned(),
                    key: key.to_owned(),
                    line,
                });
            }
            true
        }
        "workspace" => key == "main" || key == "workers",
        _ => is_config_key(key),
    };
    Ok(claims.then_some(key))
}

/// Why a `[roster]` or `[clients]` label refuses, if it does: outside the
/// agent grammar, or the `[clients]` label `env`, which is prefix syntax.
fn label_refusal(file: &Path, section: &str, line: usize, key: &str) -> Option<ConfigError> {
    if !is_agent_name(key) {
        let (file, key) = (file.to_owned(), key.to_owned());
        return Some(if section == "roster" {
            ConfigError::RosterKey { file, key, line }
        } else {
            ConfigError::ClientKey { file, key, line }
        });
    }
    (section == "clients" && key == "env").then(|| {
        client_error(
            file,
            key,
            line,
            "offending word 'env': the label is reserved prefix syntax".to_owned(),
        )
    })
}

/// Parse one client definition with the launch-command lexer. `$HOME` expands
/// to a sentinel only for structural validation; the caller's HOME is applied
/// later by [`IdentityConfig::command`].
fn parse_client(file: &Path, label: &str, line: usize, value: &str) -> Result<Client, ConfigError> {
    let parsed = crate::launch_cmd::lex_simple_command(value).map_err(|why| {
        let offending = value.split_ascii_whitespace().next().unwrap_or(value);
        client_error(
            file,
            label,
            line,
            format!("offending word '{offending}': client value is not one simple command ({why})"),
        )
    })?;
    if let Some(offending) = parsed.assignments.first() {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{offending}': an env prefix is not an executable"),
        ));
    }
    let executable = crate::launch_cmd::launch_binary(&parsed);
    if executable.index != 0 || executable.word == "env" {
        let offending = parsed.words.first().map_or("", String::as_str);
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{offending}': an env prefix is not an executable"),
        ));
    }
    let executable_source = parsed.words.first().map_or("", String::as_str);
    if executable.word.is_empty()
        || (executable.word.contains('/') && !outer_quote_body(executable_source).starts_with('/'))
    {
        return Err(client_error(
            file,
            label,
            line,
            format!(
                "offending word '{executable_source}': executable must be a basename or absolute path"
            ),
        ));
    }
    let binary_name = executable
        .word
        .rsplit('/')
        .next()
        .unwrap_or(executable.word);
    let tool = crate::tool::ToolKind::from_binary_name(binary_name);
    let mut config_home = None;
    let mut manual_resets = None;
    let mut manual_resets_note = None;
    for word in parsed.words.iter().skip(1) {
        if word.starts_with(CLIENT_HOME_KEY) {
            if config_home.is_some() {
                return Err(client_error(
                    file,
                    label,
                    line,
                    format!("offending word '{word}': config_home is declared twice"),
                ));
            }
            config_home = Some(parse_client_home(file, label, line, word, tool)?);
        } else if let Some(raw) = word.strip_prefix(CLIENT_RESETS_KEY) {
            // A bad count is an operator typo in a hint, not a launch-blocking
            // fault: ignore the key, keep the client usable, say so once.
            if manual_resets.is_some() || manual_resets_note.is_some() {
                manual_resets_note = Some(format!(
                    "{CLIENT_RESETS_KEY}declared twice; using the first"
                ));
            } else {
                match parse_manual_resets(raw) {
                    Ok(declaration) => manual_resets = Some(declaration),
                    Err(reason) => manual_resets_note = Some(reason),
                }
            }
        } else {
            return Err(client_error(
                file,
                label,
                line,
                format!(
                    "offending word '{word}': flags and extra words belong to [profiles]; only config_home=<path> and {CLIENT_RESETS_KEY}<count or expiries> may follow the executable, and config_home paths containing spaces must be quoted"
                ),
            ));
        }
    }
    Ok(Client {
        executable: executable_source.to_owned(),
        config_home,
        manual_resets,
        manual_resets_note,
        tool,
    })
}

/// The two recognized `[clients]` tail keys.
const CLIENT_HOME_KEY: &str = "config_home=";
const CLIENT_RESETS_KEY: &str = "manual_resets=";

/// The largest declared reset count ae believes. Above it the operator is
/// describing something other than resets in hand.
const MANUAL_RESETS_MAX: u8 = 9;

/// A declaration of undated resets or a bounded list of UTC expiry instants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualResets(ResetDeclaration);

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResetDeclaration {
    Count(u8),
    Expiries(std::sync::Arc<[i64]>),
}

impl ManualResets {
    pub(crate) const fn undated(count: u8) -> Self {
        Self(ResetDeclaration::Count(count))
    }

    pub(crate) fn active_at(&self, now: i64) -> Self {
        if let Some(expiries) = self.expiries() {
            let first = expiries.partition_point(|at| *at <= now);
            if first != 0 {
                return Self(ResetDeclaration::Expiries(expiries[first..].into()));
            }
        }
        self.clone()
    }

    pub(crate) fn count(&self) -> u8 {
        match &self.0 {
            ResetDeclaration::Count(count) => *count,
            ResetDeclaration::Expiries(expiries) => {
                u8::try_from(expiries.len()).unwrap_or(MANUAL_RESETS_MAX)
            }
        }
    }

    pub(crate) fn expiries(&self) -> Option<&[i64]> {
        match &self.0 {
            ResetDeclaration::Count(_) => None,
            ResetDeclaration::Expiries(expiries) => Some(expiries),
        }
    }
}

/// Read a declaration, or say in one line why it was ignored.
///
/// Counts keep their historical spelling, including leading zeroes. The
/// expiry form accepts whole minutes or seconds with an explicit UTC offset.
fn parse_manual_resets(raw: &str) -> Result<ManualResets, String> {
    let body = outer_quote_body(raw);
    let shown: String = body.chars().take(16).collect();
    if body.contains(',') || body.as_bytes().get(10) == Some(&b'T') {
        let mut expiries = Vec::new();
        for item in body.split(',') {
            if expiries.len() == usize::from(MANUAL_RESETS_MAX) {
                return Err(format!(
                    "{CLIENT_RESETS_KEY}{shown} ignored: more than {MANUAL_RESETS_MAX} expiries"
                ));
            }
            let expiry = reset_expiry(item).ok_or_else(|| {
                format!("{CLIENT_RESETS_KEY}{shown} ignored: invalid expiry or missing UTC offset")
            })?;
            expiries.push(expiry);
        }
        expiries.sort_unstable();
        return Ok(ManualResets(ResetDeclaration::Expiries(expiries.into())));
    }
    let digits = !body.is_empty() && body.bytes().all(|byte| byte.is_ascii_digit());
    let canonical = match body.trim_start_matches('0') {
        "" if digits => "0",
        rest => rest,
    };
    match canonical.as_bytes() {
        [digit] if digit.is_ascii_digit() => Ok(ManualResets::undated(digit.saturating_sub(b'0'))),
        _ if digits => Err(format!(
            "{CLIENT_RESETS_KEY}{shown} ignored: above {MANUAL_RESETS_MAX}"
        )),
        _ => Err(format!(
            "{CLIENT_RESETS_KEY}{shown} ignored: not a whole count 0-{MANUAL_RESETS_MAX}"
        )),
    }
}

fn reset_expiry(text: &str) -> Option<i64> {
    let (core, tail) = text.split_at_checked(16)?;
    let zone = if let Some(seconds) = tail.strip_prefix(':') {
        seconds.get(2..)?
    } else {
        tail
    };
    if zone != "Z" && (zone.len() != 6 || !zone.starts_with(['+', '-'])) {
        return None;
    }
    let mut timestamp = String::with_capacity(25);
    timestamp.push_str(core);
    if tail == zone {
        timestamp.push_str(":00");
    }
    timestamp.push_str(tail);
    crate::time::Timestamp::parse_micros(&timestamp).map(|micros| micros.div_euclid(1_000_000))
}

fn parse_client_home(
    file: &Path,
    label: &str,
    line: usize,
    word: &str,
    tool: crate::tool::ToolKind,
) -> Result<String, ConfigError> {
    use std::cell::Cell;

    let Some(raw_path) = word.strip_prefix("config_home=") else {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{word}': only config_home=<path> may follow the executable"),
        ));
    };
    if outer_quote_body(raw_path).starts_with('~') {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{word}': config_home must be absolute or $HOME-rooted"),
        ));
    }
    let other_variable = Cell::new(false);
    let expanded = crate::words::split(raw_path, &|name| {
        if name == "HOME" {
            Some("/__ae_home__".to_owned())
        } else {
            other_variable.set(true);
            None
        }
    })
    .map_err(|reason| client_error(file, label, line, reason))?;
    if other_variable.get() {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{word}': config_home may reference only $HOME or ${{HOME}}"),
        ));
    }
    let Some(expanded) = expanded.first().filter(|_| expanded.len() == 1) else {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{word}': config_home must be one path word"),
        ));
    };
    if !Path::new(expanded).is_absolute() {
        return Err(client_error(
            file,
            label,
            line,
            format!("offending word '{word}': config_home must be absolute or $HOME-rooted"),
        ));
    }
    if tool.adapter().config_home_env.is_none() {
        return Err(client_error(
            file,
            label,
            line,
            format!(
                "config_home is not supported for {}: its account variable is unverified",
                tool.as_str()
            ),
        ));
    }
    if tool
        .adapter()
        .config_home_default
        .is_some_and(|default| Path::new(expanded) == Path::new("/__ae_home__").join(default))
    {
        return Err(client_error(
            file,
            label,
            line,
            default_client_home_refusal(tool),
        ));
    }
    Ok(raw_path.to_owned())
}

fn default_client_home_refusal(tool: crate::tool::ToolKind) -> String {
    tool.adapter().config_home_default_refusal.to_owned()
}

fn client_error(file: &Path, client: &str, line: usize, reason: String) -> ConfigError {
    ConfigError::ClientEntry {
        file: file.to_owned(),
        client: client.to_owned(),
        line,
        reason,
    }
}

/// Strip one matching outer quote pair for structural path checks only.
fn outer_quote_body(word: &str) -> &str {
    if word.len() >= 2
        && ((word.starts_with('\'') && word.ends_with('\''))
            || (word.starts_with('"') && word.ends_with('"')))
    {
        &word[1..word.len() - 1]
    } else {
        word
    }
}

/// Refuse raw profiles whose selected client and prefix fight over ownership
/// of the harness's account variable.
fn validate_client_conflicts(cfg: &IdentityConfig) -> Result<(), ConfigError> {
    for (profile, command) in &cfg.profiles {
        let Ok(parsed) = crate::launch_cmd::lex_simple_command(command) else {
            continue;
        };
        let binary = crate::launch_cmd::launch_binary(&parsed);
        if binary.word.contains('/') {
            continue;
        }
        let Some((label, client)) = cfg.clients.iter().find(|(key, _)| key == binary.word) else {
            continue;
        };
        if client.config_home.is_some() {
            let Some(variable) = client.tool.adapter().config_home_env else {
                continue;
            };
            if crate::launch_cmd::prefix_mentions(&parsed, variable) {
                return Err(ConfigError::ClientEnvConflict {
                    profile: profile.clone(),
                    client: label.clone(),
                    variable: variable.to_owned(),
                });
            }
        }
    }
    Ok(())
}

/// The text a `[clients]` row expands to: its optional config-home assignment
/// and its executable word.
///
/// The ONE expansion. A profile substitutes this for its own first word; a
/// bare client row IS this. `profile` names the profile being resolved, or
/// `None` when the row was read on its own — it only decides which config
/// section a refusal points at.
fn client_replacement(
    profile: Option<&str>,
    label: &str,
    client: &Client,
    home: Option<&Path>,
) -> Result<String, ConfigError> {
    let mut replacement = client.executable.clone();
    let Some(config_home) = &client.config_home else {
        return Ok(replacement);
    };
    let Some(variable) = client.tool.adapter().config_home_env else {
        return Err(ConfigError::ClientHome {
            profile: profile.map(str::to_owned),
            client: label.to_owned(),
            reason: format!(
                "config_home is not supported for {}: its account variable is unverified",
                client.tool.as_str()
            ),
        });
    };
    let expanded = expand_client_home(profile, label, config_home, client.tool, home)?;
    replacement = format!(
        "{variable}={} {replacement}",
        crate::words::shell_quote(&expanded)
    );
    Ok(replacement)
}

fn expand_client_home(
    profile: Option<&str>,
    client: &str,
    raw: &str,
    tool: crate::tool::ToolKind,
    home: Option<&Path>,
) -> Result<String, ConfigError> {
    use std::cell::Cell;

    let home_unavailable = Cell::new(false);
    let expanded = crate::words::split(raw, &|name| {
        if name == "HOME" {
            if let Some(path) = home {
                Some(path.to_string_lossy().into_owned())
            } else {
                home_unavailable.set(true);
                None
            }
        } else {
            None
        }
    })
    .map_err(|reason| ConfigError::ClientHome {
        profile: profile.map(str::to_owned),
        client: client.to_owned(),
        reason,
    })?;
    if home_unavailable.get() {
        return Err(ConfigError::ClientHome {
            profile: profile.map(str::to_owned),
            client: client.to_owned(),
            reason: "HOME unavailable".to_owned(),
        });
    }
    let Some(path) = expanded.first().filter(|_| expanded.len() == 1) else {
        return Err(ConfigError::ClientHome {
            profile: profile.map(str::to_owned),
            client: client.to_owned(),
            reason: "config_home did not resolve to one path".to_owned(),
        });
    };
    if !Path::new(path).is_absolute() {
        return Err(ConfigError::ClientHome {
            profile: profile.map(str::to_owned),
            client: client.to_owned(),
            reason: "config_home did not resolve to an absolute path".to_owned(),
        });
    }
    if let (Some(home), Some(default)) = (home, tool.adapter().config_home_default)
        && Path::new(path) == home.join(default)
    {
        return Err(ConfigError::ClientHome {
            profile: profile.map(str::to_owned),
            client: client.to_owned(),
            reason: default_client_home_refusal(tool),
        });
    }
    Ok(path.clone())
}

/// Replace `key`'s value in place (keeping its position), else append.
fn upsert<T>(rows: &mut Vec<(String, T)>, key: &str, value: T) {
    match rows.iter_mut().find(|(k, _)| k == key) {
        Some((_, existing)) => *existing = value,
        None => rows.push((key.to_owned(), value)),
    }
}

fn upsert_client(rows: &mut Vec<(String, Client)>, key: &str, value: Client) {
    match rows.iter_mut().find(|(k, _)| k == key) {
        Some((_, existing)) => *existing = value,
        None => rows.push((key.to_owned(), value)),
    }
}

/// One seat of a launch: the slot it takes, its identity, and the profile
/// resolved into the command it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    /// `main` or `worker.<n>`.
    pub slot: String,
    /// The agent's name — its identity.
    pub name: String,
    /// The profile bound in `[roster]`.
    pub profile: String,
    /// The client override honored for this seat, if any: a `profile@client`
    /// launch selection replaced the profile's own client with this label.
    /// `None` is the whole legacy shape — no override was honored.
    pub client_override: Option<String>,
    /// Whether the CURRENT resolution proved the honored pairing: a label
    /// the launcher could not resolve (`Unknown`) is honored for the pane
    /// but never recorded — minting that fact would manufacture evidence.
    pub store_proven: bool,
    /// The profile's launch command after one-shot client expansion.
    pub command: ResolvedCommand,
    /// The RAW leading-assignment span (`cmd.assign`), byte-exact from the
    /// command — empty when there are none.
    pub assign_span: String,
    /// The RAW argv span (`cmd.argv`), byte-exact from the command.
    pub argv_span: String,
    /// The binary name the validated parse found (`agent_bin.<slot>`), path
    /// stripped, `env` prefix peeled.
    pub binary: String,
    /// Which harness that is.
    pub tool: crate::tool::ToolKind,
    /// The codex service tier `[fast]` records for this seat at its
    /// creation; `None` when no row names it.
    pub tier: Option<crate::meta::Tier>,
}

/// One way the workspace roster is not launchable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// `[workspace] main` never set (and no override).
    MainMissing,
    /// `[workspace] workers` has an empty entry (`a,,b`, a trailing comma).
    EmptyWorker {
        /// 1-based position in the list.
        position: usize,
    },
    /// A seat name outside the agent-name grammar (an `alias:name` included).
    BadName {
        /// `workspace.main`, `workspace.workers` or `use`.
        seat: String,
        /// The name as written.
        name: String,
    },
    /// A seat name with no `[roster]` binding.
    NotInRoster {
        /// Where it was named.
        seat: String,
        /// The name.
        name: String,
    },
    /// A name taking two seats.
    NameTwice {
        /// Where the repeat was named.
        seat: String,
        /// The name.
        name: String,
    },
    /// A roster binding to a profile `[profiles]` does not define.
    ProfileMissing {
        /// The roster name.
        name: String,
        /// The profile it names.
        profile: String,
    },
    /// A launch command that is not ONE SIMPLE COMMAND (the command execution
    /// contract): an operator, comment, redirection, substitution or grouping
    /// outside quotes would detach the fixed suffix; a malformed line or one
    /// with no command word cannot run at all.
    CommandRefused {
        /// The seat name.
        name: String,
        /// The profile whose command failed.
        profile: String,
        /// Why.
        why: crate::launch_cmd::Refusal,
    },
    /// A selected client command could not resolve its config home.
    CommandResolution {
        /// The seat name.
        name: String,
        /// The profile whose command failed.
        profile: String,
        /// Why resolution failed.
        why: String,
    },
    /// A `[fast]` row for a seat whose client has no service-tier switch in
    /// [`crate::tool::ToolKind::tier_argv`]: ae never drops it or passes it on.
    FastUnsupported {
        /// The seat name.
        name: String,
        /// The profile it runs.
        profile: String,
        /// The tool that profile runs.
        tool: crate::tool::ToolKind,
    },
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MainMissing => {
                write!(
                    f,
                    "workspace.main is not set — name the standing main seat."
                )
            }
            Self::EmptyWorker { position } => {
                write!(
                    f,
                    "workspace.workers has an empty entry at position {position}."
                )
            }
            Self::BadName { seat, name } => write!(
                f,
                "{seat}: invalid agent name '{name}'. Names must match {AGENT_NAME_GRAMMAR} — a v2 seat is a bare name bound in [roster], never alias:name."
            ),
            Self::NotInRoster { seat, name } => {
                write!(f, "{seat}: '{name}' is not bound to a profile in [roster].")
            }
            Self::NameTwice { seat, name } => write!(
                f,
                "{seat}: '{name}' is named more than once across main and workers — a name is one seat."
            ),
            Self::ProfileMissing { name, profile } => write!(
                f,
                "[roster] {name} = {profile}: profile '{profile}' is not defined in [profiles]."
            ),
            Self::CommandRefused { name, profile, why } => write!(
                f,
                "[profiles] {profile} (seat '{name}'): the launch command must be one simple command — it has {why}."
            ),
            Self::CommandResolution { name, profile, why } => write!(
                f,
                "[profiles] {profile} (seat '{name}'): the client command could not be resolved — {why}."
            ),
            Self::FastUnsupported {
                name,
                profile,
                tool,
            } => write!(
                f,
                "[fast] {name}: seat '{name}' runs profile '{profile}' on {}, which has no service-tier switch ae knows (it has one for: {}) — remove the [fast] {name} row or bind '{name}' to such a profile.",
                tool.as_str(),
                crate::tool::ToolKind::tier_clients()
            ),
        }
    }
}

/// The refusal a launcher prints: one line per violation, in config order.
#[must_use]
pub fn render_violations(violations: &[Violation]) -> String {
    let mut out = String::from("Error: the workspace roster is not launchable:\n");
    for violation in violations {
        out.push_str("  - ");
        out.push_str(&violation.to_string());
        out.push('\n');
    }
    out
}

/// The seats `[workspace]` states, as `(seat label, name)` in config order, and the
/// violations in stating them: no main, or an empty worker entry.
pub(crate) fn stated_seats(
    main_seat: &str,
    main: Option<&str>,
    workers: Option<&str>,
) -> (Vec<(String, String)>, Vec<Violation>) {
    let mut violations = Vec::new();
    let mut named: Vec<(String, String)> = Vec::new();
    match main.map(str::trim) {
        Some(name) if !name.is_empty() => named.push((main_seat.to_owned(), name.to_owned())),
        _ => violations.push(Violation::MainMissing),
    }
    if let Some(workers) = workers {
        for (index, entry) in workers.split(',').enumerate() {
            let name = entry.trim();
            if name.is_empty() {
                // A lone empty value (`workers =` never parses; but `workers = ""`
                // does) means "no workers", not an empty seat.
                if workers.trim().is_empty() {
                    break;
                }
                violations.push(Violation::EmptyWorker {
                    position: index + 1,
                });
                continue;
            }
            named.push(("workspace.workers".to_owned(), name.to_owned()));
        }
    }
    (named, violations)
}

/// What is wrong with a seat's NAME alone: outside the grammar, or one a seat already
/// listed in `seen` holds.
pub(crate) fn name_defect(seat: &str, name: &str, seen: &[&str]) -> Option<Violation> {
    if !is_agent_name(name) {
        return Some(Violation::BadName {
            seat: seat.to_owned(),
            name: name.to_owned(),
        });
    }
    seen.contains(&name).then(|| Violation::NameTwice {
        seat: seat.to_owned(),
        name: name.to_owned(),
    })
}

/// The violations a fresh launch finds in the seat NAMES `[workspace]` states, whatever
/// `[profiles]` and `[roster]` say: no main, an empty worker entry, a name outside the
/// grammar, a name two seats share. [`launch_plan`](crate::session_launch::launch_plan)
/// raises the same ones from the same code, in the same order, so a caller that must
/// refuse what a launch would refuse before it has launched can print them with
/// [`render_violations`].
#[must_use]
pub fn roster_name_violations(main: Option<&str>, workers: Option<&str>) -> Vec<Violation> {
    let (named, mut violations) = stated_seats("workspace.main", main, workers);
    let mut seen: Vec<&str> = Vec::new();
    for (seat, name) in &named {
        match name_defect(seat, name, &seen) {
            Some(violation) => violations.push(violation),
            None => seen.push(name),
        }
    }
    violations
}

/// Read arbitrary `[workspace]` keys, layering `local` over `global` — the
/// launch operation's own `get_config workspace.<key>` reads (`layout`, `copy`,
/// `watchdog`/`loop`, `orchestrator`/`hub`/`meta`).
#[must_use]
pub fn read_workspace_keys(
    global: Option<&Path>,
    local: Option<&Path>,
    keys: &[&str],
) -> Vec<Option<String>> {
    read_workspace_keys_with_identity_sections(global, local, keys).0
}

/// Read one global `[workspace]` key while preserving an explicit malformed
/// value. Generic config overlays intentionally skip malformed entries; a
/// default-on safety policy must distinguish those entries from absence.
///
/// # Errors
///
/// The selected file could not be read, or an explicit occurrence of `key`
/// does not use the shared config entry grammar.
pub fn read_global_workspace_key(file: &Path, key: &str) -> Result<Option<String>, String> {
    match read_global_text(file)? {
        Some(text) => workspace_key_in(file, &text, key),
        None => Ok(None),
    }
}

/// The global config's text, or `None` when there is no file.
///
/// # Errors
///
/// The file exists and could not be read.
pub fn read_global_text(file: &Path) -> Result<Option<String>, String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: reads the same selected global INI config as the frozen config parser — see clippy.toml"
    )]
    let read = std::fs::read_to_string(file);
    match read {
        Ok(text) => Ok(Some(text)),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(format!("could not read global config: {why}")),
    }
}

/// [`read_global_workspace_key`] over text already read; `file` names it in a
/// refusal.
///
/// # Errors
///
/// An explicit occurrence of `key` does not use the shared entry grammar.
pub fn workspace_key_in(file: &Path, text: &str, key: &str) -> Result<Option<String>, String> {
    workspace_key_occurrences(file, text, key)?
        .pop()
        .transpose()
}

/// Every `[workspace]` claim of `key` in `text`, in order, each its own result:
/// the value, or why that line does not use the shared entry grammar.
///
/// # Errors
///
/// The text is outside the shared line grammar.
fn workspace_key_occurrences(
    file: &Path,
    text: &str,
    key: &str,
) -> Result<Vec<Result<String, String>>, String> {
    let mut section = String::new();
    let mut found = Vec::new();
    for item in config_lines(file, text) {
        let ConfigLine::Plain(_, raw) = item.map_err(|why| why.to_string())? else {
            continue;
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = section_header(line) {
            section = name;
            continue;
        }
        if section != "workspace" || line.starts_with('#') {
            continue;
        }
        if key_claim(line) == Some(key) {
            found.push(
                parse_entry(line)
                    .filter(|(parsed, _)| *parsed == key)
                    .map(|(_, value)| value)
                    .ok_or_else(|| format!("{key} has an invalid value")),
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix(key)
            && (rest.is_empty()
                || rest
                    .bytes()
                    .next()
                    .is_some_and(|byte| byte.is_ascii_whitespace()))
        {
            found.push(Err(format!("{key} is malformed")));
        }
    }
    Ok(found)
}

/// The global `[workspace] auto_effort` ruling: whether the watchdog moves a
/// lead seat's effort on quota pressure, and a resume replays a move ae proved
/// and recorded. Absent is `Off`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoEffort {
    On,
    /// The kill switch: a resume drops the seat's record.
    Off,
    /// Neither replays nor drops; carries the escaped reason.
    Unusable(String),
}

/// [`AutoEffort`] over global text already read. STRICT, unlike the other
/// switches: none, or one occurrence of exact `on` or `off`; a second
/// occurrence or any claim outside the grammar is doubt, never last-wins.
#[must_use]
pub fn auto_effort_in(file: &Path, text: &str) -> AutoEffort {
    let unusable = |why: &str| AutoEffort::Unusable(why.escape_debug().to_string());
    match workspace_key_occurrences(file, text, "auto_effort") {
        Err(why) => unusable(&why),
        Ok(found) => match found.as_slice() {
            [] => AutoEffort::Off,
            [Ok(value)] if value.trim() == "on" => AutoEffort::On,
            [Ok(value)] if value.trim() == "off" => AutoEffort::Off,
            [Ok(value)] => unusable(&format!("{value:?} is not on or off")),
            [Err(why)] => unusable(why),
            _ => unusable("auto_effort is set more than once"),
        },
    }
}

/// GLOBAL ONLY, like `restore`, so a project `.ae/config` never votes. No
/// file is `Off`; a file ae cannot read is `Unusable`.
#[must_use]
pub fn global_auto_effort(global: Option<&Path>) -> AutoEffort {
    let Some(file) = global else {
        return AutoEffort::Off;
    };
    match read_global_text(file) {
        Ok(None) => AutoEffort::Off,
        Ok(Some(text)) => auto_effort_in(file, &text),
        Err(why) => AutoEffort::Unusable(why.escape_debug().to_string()),
    }
}

/// The raw global `[workspace] fleet_order` value, or `""` when there is none.
///
/// GLOBAL ONLY, through the same reader `auto_upgrade` uses: where the fleet
/// sits on the status line is a property of this machine, not of whichever
/// project directory a session happens to be in, so a project `.ae/config` never
/// gets a vote. Missing, unreadable and malformed all read as absent — the strip
/// has to draw, and a bad line is `ae doctor`'s to report.
#[must_use]
pub fn global_fleet_order(global: Option<&Path>) -> String {
    global
        .and_then(|file| {
            read_global_workspace_key(file, "fleet_order")
                .ok()
                .flatten()
        })
        .unwrap_or_default()
}

/// The global `[workspace] restore` ruling: whether bare `ae` restores the
/// sessions a crashed tmux server held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restore {
    On,
    Off,
    /// Restores like `On`; carries the escaped reason for the one note.
    Unusable(String),
}

/// GLOBAL ONLY, through the reader `auto_upgrade` uses, so a project
/// `.ae/config` never votes. Absent and exact `on` restore silently, exact
/// `off` disables; any other value and every reader error restores and is named.
#[must_use]
pub fn global_restore(global: Option<&Path>) -> Restore {
    match global_switch(global, "restore") {
        Ok(true) => Restore::On,
        Ok(false) => Restore::Off,
        Err(why) => Restore::Unusable(why),
    }
}

/// The global `[workspace] orchestrator_autostart` ruling: whether starting ae
/// also starts or resumes the orchestrator seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrchestratorAutostart {
    On,
    Off,
    /// Starts NOTHING, like `Off`: a start the owner may have tried to switch
    /// off fails closed; carries the escaped reason for the one note.
    Unusable(String),
}

/// GLOBAL ONLY, through the reader `restore` uses, so a project `.ae/config`
/// never votes. Absent and exact `on` start, exact `off` does not; any other
/// value and every reader error start nothing and are named.
#[must_use]
pub fn global_orchestrator_autostart(global: Option<&Path>) -> OrchestratorAutostart {
    match global_switch(global, "orchestrator_autostart") {
        Ok(true) => OrchestratorAutostart::On,
        Ok(false) => OrchestratorAutostart::Off,
        Err(why) => OrchestratorAutostart::Unusable(why),
    }
}

/// The global `[workspace] auto_trust` ruling: whether ae answers a measured
/// folder-trust prompt for a seat's own folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoTrust {
    On,
    Off,
    /// Answers NOTHING, like `Off` — a path that presses keys fails closed;
    /// carries the escaped reason for the one note.
    Unusable(String),
}

impl AutoTrust {
    /// Whether this ruling lets ae answer.
    #[must_use]
    pub fn answers(&self) -> bool {
        *self == Self::On
    }
}

/// The global `[workspace] relay_replies` ruling: whether an orchestrator's
/// chat draws, and the phone bridge forwards, the raw `reply <nonce> from
/// <seat>: …` line `relay --status` journals for each relayed answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RelayReplies {
    /// Quiet, the default: only the orchestrator's own words and the receipt.
    #[default]
    Hidden,
    /// Exactly `on`: the raw line, as before the key existed.
    Shown,
}

/// GLOBAL ONLY, so a project `.ae/config` never votes. Exactly `on` shows the
/// raw line; an absent file, an absent key, `off`, any other value and every
/// reader error hide it.
#[must_use]
pub fn global_relay_replies(global: Option<&Path>) -> RelayReplies {
    let Some(file) = global else {
        return RelayReplies::Hidden;
    };
    match read_global_workspace_key(file, "relay_replies") {
        Ok(Some(value)) if value.trim() == "on" => RelayReplies::Shown,
        _ => RelayReplies::Hidden,
    }
}

/// The global `[workspace] version_probe` ruling: whether each tool start asks
/// the seat's own harness for `--version` and records the answer as
/// `version.<slot>` (`ae list` and `ae doctor` then show it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionProbe {
    /// No question is asked, the default: a start runs nothing but the tool.
    #[default]
    Off,
    /// Exactly `on`: one `--version` call per start, three seconds at most.
    On,
}

impl VersionProbe {
    /// Whether a start asks.
    #[must_use]
    pub const fn asks(self) -> bool {
        matches!(self, Self::On)
    }
}

/// GLOBAL ONLY, so a project `.ae/config` never votes. Exactly `on` asks; an
/// absent file, an absent key, `off`, any other value and every reader error
/// ask nothing, because the question starts a program on every launch.
#[must_use]
pub fn global_version_probe(global: Option<&Path>) -> VersionProbe {
    let Some(file) = global else {
        return VersionProbe::Off;
    };
    match read_global_text(file) {
        Ok(Some(text)) => version_probe_in(file, &text),
        _ => VersionProbe::Off,
    }
}

/// [`global_version_probe`] over text already read; `file` names it in a
/// refusal that is then read as `Off`.
#[must_use]
pub fn version_probe_in(file: &Path, text: &str) -> VersionProbe {
    match workspace_key_in(file, text, "version_probe") {
        Ok(Some(value)) if value.trim() == "on" => VersionProbe::On,
        _ => VersionProbe::Off,
    }
}

/// GLOBAL ONLY, through the same reader as `restore`, so a project
/// `.ae/config` never votes. Absent and exact `on` answer, exact `off` does
/// not; any other value and every reader error answers nothing and is named.
#[must_use]
pub fn global_auto_trust(global: Option<&Path>) -> AutoTrust {
    match global_switch(global, "auto_trust") {
        Ok(true) => AutoTrust::On,
        Ok(false) => AutoTrust::Off,
        Err(why) => AutoTrust::Unusable(why),
    }
}

/// A global-only `on`/`off` key: absent and exact `on` are `true`, exact `off`
/// is `false`, trimmed, last line wins; anything else is the escaped reason.
fn global_switch(global: Option<&Path>, key: &str) -> Result<bool, String> {
    let Some(file) = global else {
        return Ok(true);
    };
    match read_global_workspace_key(file, key) {
        Err(why) => Err(why.escape_debug().to_string()),
        Ok(value) => match value.as_deref().map(str::trim) {
            None | Some("on") => Ok(true),
            Some("off") => Ok(false),
            Some(other) => Err(format!("{other:?} is not on or off")),
        },
    }
}

/// The most names `[workspace] reserved_systems` may carry.
pub const RESERVED_SYSTEMS_MAX: usize = 16;

/// The most characters one reserved name may carry.
pub const RESERVED_NAME_MAX_CHARS: usize = 64;

/// What a reserved name may hold besides letters and digits. A name starts
/// with a letter or digit, so none of these can lead it.
const RESERVED_NAME_MARKS: &str = " -._&+/'";

/// The global `[workspace] reserved_systems` and `reserved_organisation`: the
/// production systems and the organisation a relay's reserved items name. A
/// seat reads them as part of its instructions, so each name is held to a
/// closed character set. An absent or refused key leaves its generic words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reserved {
    /// The reserved production systems, in the order written; empty when the
    /// key is absent or refused.
    pub systems: Vec<String>,
    /// The organisation whose commitments are reserved; `None` when the key is
    /// absent or refused.
    pub organisation: Option<String>,
    /// Each refused key with its escaped reason, once per key; a file ae
    /// cannot read is one refusal that names both.
    pub refused: Vec<(&'static str, String)>,
}

impl Reserved {
    /// Neither key can be read: one refusal, and both keep the generic words.
    fn unreadable(why: &str) -> Self {
        Self {
            refused: vec![(
                "reserved_systems and reserved_organisation",
                why.escape_debug().to_string(),
            )],
            ..Self::default()
        }
    }
}

/// [`Reserved`] over global text already read; `file` names it in a refusal.
/// STRICT, like [`auto_effort_in`]: a key set twice, claimed outside the entry
/// grammar or holding one bad name is refused WHOLE, so no part of a doubtful
/// value ever narrows the guard. Each key is judged on its own.
#[must_use]
pub fn reserved_in(file: &Path, text: &str) -> Reserved {
    let claims = |key| workspace_key_occurrences(file, text, key);
    let (systems, organisation) =
        match (claims("reserved_systems"), claims("reserved_organisation")) {
            (Ok(systems), Ok(organisation)) => (systems, organisation),
            (Err(why), _) | (_, Err(why)) => return Reserved::unreadable(&why),
        };
    let mut reserved = Reserved::default();
    match sole_claim(&systems).and_then(|value| value.map_or(Ok(Vec::new()), reserved_systems)) {
        Ok(names) => reserved.systems = names,
        Err(why) => reserved.refused.push(("reserved_systems", why)),
    }
    match sole_claim(&organisation).and_then(|value| value.map(reserved_name).transpose()) {
        Ok(name) => reserved.organisation = name,
        Err(why) => reserved.refused.push(("reserved_organisation", why)),
    }
    reserved
}

/// The one value `claims` holds, `None` when there is none.
fn sole_claim(claims: &[Result<String, String>]) -> Result<Option<&str>, String> {
    match claims {
        [] => Ok(None),
        [Ok(value)] => Ok(Some(value)),
        [Err(why)] => Err(why.escape_debug().to_string()),
        _ => Err("it is set more than once".to_owned()),
    }
}

/// The comma-separated names of `value`, every one of them legal.
fn reserved_systems(value: &str) -> Result<Vec<String>, String> {
    // One name past the cap is enough to refuse, however long the row is.
    let names = value
        .split(',')
        .take(RESERVED_SYSTEMS_MAX + 1)
        .map(reserved_name)
        .collect::<Result<Vec<_>, _>>()?;
    if names.len() > RESERVED_SYSTEMS_MAX {
        return Err(format!("it names more than {RESERVED_SYSTEMS_MAX} systems"));
    }
    Ok(names)
}

/// One reserved name: `raw` without its outer spaces, or why it is none.
fn reserved_name(raw: &str) -> Result<String, String> {
    let name = raw.trim_matches(' ');
    if name.is_empty() {
        return Err("a name is empty".to_owned());
    }
    if name.chars().count() > RESERVED_NAME_MAX_CHARS {
        return Err(format!(
            "a name is longer than {RESERVED_NAME_MAX_CHARS} characters"
        ));
    }
    let legal = name.starts_with(char::is_alphanumeric)
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || RESERVED_NAME_MARKS.contains(ch));
    if !legal {
        return Err(format!(
            "{name:?} is not a name: it starts with a letter or digit and holds only letters, \
             digits, spaces and - . _ & + / '"
        ));
    }
    Ok(name.to_owned())
}

/// GLOBAL ONLY: `global` is the file a session recorded as its global config,
/// so a project `.ae/config` and the orchestrator seat's overlay never vote.
/// No file is unset; a file ae cannot read is one refusal.
#[must_use]
pub fn global_reserved(global: Option<&Path>) -> Reserved {
    let Some(file) = global else {
        return Reserved::default();
    };
    match read_global_text(file) {
        Ok(None) => Reserved::default(),
        Ok(Some(text)) => reserved_in(file, &text),
        Err(why) => Reserved::unreadable(&why),
    }
}

/// The `[workspace] chat` ruling: whether a launch opens the chat as the
/// session's first window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatWindow {
    On,
    Off,
    /// Window 0 runs `ae app` in place of the chat.
    App,
    /// Opens like `On`; carries the escaped reason for the one note.
    Unusable(String),
}

/// Absent and exact `on` open the chat window silently, exact `off` keeps the
/// layout without it, exact `app` runs `ae app` there; any other value opens
/// the chat and is named.
#[must_use]
pub fn chat_window(value: Option<&str>) -> ChatWindow {
    match value.map(str::trim) {
        None | Some("on") => ChatWindow::On,
        Some("off") => ChatWindow::Off,
        Some("app") => ChatWindow::App,
        Some(other) => ChatWindow::Unusable(format!("{other:?} is not on, off or app")),
    }
}

/// The `chat` ruling of the session recorded at `dir`, read as its launch read
/// it: the global config its meta recorded, else `global`, under the local
/// overlay the meta selects. A meta naming no origin and no overlay reads no
/// local file, so the caller's working directory never decides.
#[must_use]
pub(crate) fn session_chat_window(dir: &Path, global: &Path) -> ChatWindow {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let value = |key| crate::lifecycle::meta_value(&bytes, key);
    let recorded = value("config");
    let global = if recorded.is_empty() {
        global.to_path_buf()
    } else {
        PathBuf::from(recorded)
    };
    let origin = value("origin");
    let local = if origin.is_empty() && value(LOCAL_CONFIG_KEY).is_empty() {
        None
    } else {
        local_overlay(dir, &origin)
    };
    workspace_chat_window(Some(&global), local.as_deref())
}

/// The `chat` ruling a launch reads: `local` over `global`, through the reader
/// that keeps a malformed entry, so a declaration the generic overlay would
/// skip is named rather than read as absent.
#[must_use]
pub fn workspace_chat_window(global: Option<&Path>, local: Option<&Path>) -> ChatWindow {
    let read =
        |file: Option<&Path>| file.map_or(Ok(None), |file| read_global_workspace_key(file, "chat"));
    let value = match read(local) {
        Ok(None) => read(global),
        declared => declared,
    };
    match value {
        Err(why) => ChatWindow::Unusable(why.escape_debug().to_string()),
        Ok(value) => chat_window(value.as_deref()),
    }
}

/// Split a `fleet_order` value into the names ae will order by and the entries
/// it threw away.
///
/// The list grammar is `workers`': comma-separated, whitespace-trimmed. Nothing
/// here is an error — an illegal name, or one repeating a name already taken, is
/// dropped and handed back so `ae doctor` can say it once.
#[must_use]
pub fn fleet_order_entries(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut names: Vec<String> = Vec::new();
    let mut ignored: Vec<String> = Vec::new();
    for entry in raw.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if !crate::session_launch::name::is_session_name(entry)
            || names.iter().any(|taken| taken == entry)
        {
            ignored.push(entry.to_owned());
            continue;
        }
        names.push(entry.to_owned());
    }
    (names, ignored)
}

/// One `key = value` line of a section, as written: the key it claims, its
/// value (`None` when the value is not in the entry grammar) and its 1-based
/// line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionEntry {
    pub key: String,
    pub value: Option<String>,
    pub line: usize,
}

/// Every entry of `[section]` in config text already read, in file order. A
/// commented-out entry claims nothing; the caller judges each key and value,
/// so nothing here is dropped silently. `file` names the text in a refusal.
///
/// # Errors
///
/// The text is not config text.
pub fn section_entries(file: &Path, text: &str, wanted: &str) -> Result<Vec<SectionEntry>, String> {
    let entries = section_claims(file, text, wanted)?.into_iter();
    Ok(entries
        .map(|(line, key, claim)| SectionEntry {
            key: key.to_owned(),
            value: entry_value(claim),
            line,
        })
        .collect())
}

/// [`section_entries`] for a row grammar of its own: each key with the text after its `=` as
/// written, cut at `#` and trimmed. No outer quotes are taken off, so a whole value in quotes
/// is the row grammar's to judge.
pub(crate) fn section_rows<'a>(
    file: &'a Path,
    text: &'a str,
    wanted: &str,
) -> Result<Vec<(&'a str, &'a str)>, String> {
    let rows = section_claims(file, text, wanted)?.into_iter();
    Ok(rows
        .map(|(_, key, claim)| {
            let value = claim.split_once('=').map_or("", |(_, value)| value);
            let value = value.split_once('#').map_or(value, |(value, _)| value);
            (key, value.trim())
        })
        .collect())
}

/// Every non-blank line of `[section]` that is not a whole-line `#` comment, with its 1-based
/// number, trimmed: a row grammar that must name a line without `=` reads it here. A block
/// opener elsewhere in the file still ends the walk with its error.
pub(crate) fn section_lines<'a>(
    file: &'a Path,
    text: &'a str,
    wanted: &str,
) -> Result<Vec<(usize, &'a str)>, String> {
    let mut section = String::new();
    let mut lines = Vec::new();
    for item in config_lines(file, text) {
        let ConfigLine::Plain(line, raw) = item.map_err(|why| why.to_string())? else {
            continue;
        };
        let trimmed = raw.trim();
        if let Some(name) = section_header(trimmed) {
            section = name;
        } else if section == wanted && !trimmed.is_empty() && !trimmed.starts_with('#') {
            lines.push((line, trimmed));
        }
    }
    Ok(lines)
}

/// Every key-claiming line of `[section]`: its 1-based number, its key and the trimmed line.
fn section_claims<'a>(
    file: &'a Path,
    text: &'a str,
    wanted: &str,
) -> Result<Vec<(usize, &'a str, &'a str)>, String> {
    let mut section = String::new();
    let mut claims = Vec::new();
    for item in config_lines(file, text) {
        let ConfigLine::Plain(line, raw) = item.map_err(|why| why.to_string())? else {
            continue;
        };
        let trimmed = raw.trim();
        if let Some(name) = section_header(trimmed) {
            section = name;
        } else if section == wanted
            && let Some(key) = key_claim(trimmed)
        {
            claims.push((line, key, trimmed));
        }
    }
    Ok(claims)
}

/// Read `[workspace]` keys and report whether the local file carries legacy
/// identity sections. The latter are metadata for compatibility notices only:
/// callers that own identity globally must not parse or overlay those rows.
#[must_use]
pub fn read_workspace_keys_with_identity_sections(
    global: Option<&Path>,
    local: Option<&Path>,
    keys: &[&str],
) -> (Vec<Option<String>>, bool, bool) {
    let mut found: Vec<Option<String>> = vec![None; keys.len()];
    let mut local_has_profiles = false;
    let mut local_has_roster = false;
    for (is_local, file) in [(false, global), (true, local)] {
        let Some(file) = file else { continue };
        let Ok(text) = read_selected(file) else {
            continue;
        };
        overlay_workspace_keys(file, &text, keys, &mut found, |section| {
            if is_local {
                local_has_profiles |= section == "profiles";
                local_has_roster |= section == "roster";
            }
        });
    }
    (found, local_has_profiles, local_has_roster)
}

/// [`read_workspace_keys`] over texts already read, the global one first: a key a later text
/// states wins, and a path only names its text.
pub(crate) fn workspace_keys_in(layers: &[(&Path, &str)], keys: &[&str]) -> Vec<Option<String>> {
    let mut found = vec![None; keys.len()];
    for (file, text) in layers {
        overlay_workspace_keys(file, text, keys, &mut found, |_| {});
    }
    found
}

/// Layer the `[workspace]` keys of one text over `found`, naming every section it opens.
fn overlay_workspace_keys(
    file: &Path,
    text: &str,
    keys: &[&str],
    found: &mut [Option<String>],
    mut opened: impl FnMut(&str),
) {
    let mut section = String::new();
    for item in config_lines(file, text) {
        // Lenient BY DESIGN: this is the compatibility-notice reader, and
        // the identity parse refuses a bad block first; here it just ends
        // the file's contribution rather than failing a caller that has no
        // error channel.
        let Ok(item) = item else {
            break;
        };
        let ConfigLine::Plain(_, raw) = item else {
            continue;
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = section_header(line) {
            opened(&name);
            section = name;
            continue;
        }
        if section != "workspace" {
            continue;
        }
        if let Some((key, value)) = parse_entry(line)
            && let Some(slot) = keys
                .iter()
                .position(|wanted| *wanted == key)
                .and_then(|index| found.get_mut(index))
        {
            *slot = Some(value);
        }
    }
}

#[cfg(test)]
#[path = "config/banked_grammar_spec.rs"]
mod banked_grammar_spec;
#[cfg(test)]
#[path = "config/desk_template_spec.rs"]
mod desk_template_spec;
#[cfg(test)]
#[path = "config/deskbl_prompt_spec.rs"]
mod deskbl_prompt_spec;
#[cfg(test)]
#[path = "config/overlay_spec.rs"]
mod overlay_spec;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;

    /// `[fast]`: `on` is Fast, `off` the explicit standard tier, a later row
    /// of the same name wins, a name with no row has no tier, and any other
    /// value or a key that is no agent name refuses by name and line.
    #[test]
    fn the_fast_section_reads_on_and_off_and_refuses_the_rest() {
        use crate::meta::Tier;
        let cfg = parse_identity("[fast]\nlead = on\ncolead = off\nworker = on\n")
            .expect("valid [fast] rows");
        assert_eq!(cfg.fast("lead"), Some(Tier::Fast));
        assert_eq!(cfg.fast("colead"), Some(Tier::Standard));
        assert_eq!(cfg.fast("worker"), Some(Tier::Fast));
        assert_eq!(cfg.fast("nobody"), None);
        for (text, key) in [
            ("[fast]\nlead = yes\n", "lead"),
            ("[fast]\nlead = ON\n", "lead"),
            ("[fast]\n-lead = on\n", "-lead"),
        ] {
            let refused = parse_identity(text).expect_err(text).to_string();
            assert!(
                refused.contains("[fast]") && refused.contains(key) && refused.contains(":2:"),
                "{text:?}: {refused}"
            );
        }
    }

    /// Write `text` to a fresh temp file and return its path (kept alive by the
    /// returned `NamedTemp`).
    pub(crate) struct NamedTemp(std::path::PathBuf);
    impl NamedTemp {
        pub(crate) fn new(tag: &str, text: &str) -> Self {
            // Unique per INSTANCE (pid + atomic counter), not per tag: plain
            // `cargo test` runs these in threads, and a shared `v2` path made
            // tests overwrite each other's file (colead round-2 IMPORTANT-3).
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ae-config-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let mut f = std::fs::File::create(&path).expect("temp config");
            f.write_all(text.as_bytes()).expect("write config");
            Self(path)
        }
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for NamedTemp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn only_a_missing_file_reads_as_absent() {
        let file = NamedTemp::new("read-present", "[profiles]\n");
        assert_eq!(
            read_present(file.path()),
            Ok(Some("[profiles]\n".to_owned()))
        );
        assert_eq!(read_selected(file.path()), Ok("[profiles]\n".to_owned()));
        let absent = file.path().with_extension("absent");
        assert_eq!(read_present(&absent), Ok(None));
        assert_eq!(
            read_selected(&absent),
            Err(ConfigError::Unreadable(absent.clone()))
        );
        for unreadable in [std::env::temp_dir(), file.path().join("under")] {
            assert_eq!(
                read_present(&unreadable),
                Err(ConfigError::Unreadable(unreadable.clone()))
            );
        }
    }

    #[test]
    fn a_row_keeps_its_own_quotes_and_ends_at_a_comment() {
        let text = "[other]\na = no\n[rows]\na = \"b c\"  # d\nb = \"c # d\"\n# c = no\nd =\n\
                    bare\ne = f = g\n[prompt]\ninstructions = \"\"\"\n[rows]\nf = no\n\"\"\"\n";
        let file = Path::new("config");
        assert_eq!(
            section_rows(file, text, "rows"),
            Ok(vec![
                ("a", "\"b c\""),
                ("b", "\"c"),
                ("d", ""),
                ("e", "f = g")
            ])
        );
        let keys: Vec<String> = section_entries(file, text, "rows")
            .expect("config text")
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        assert_eq!(keys, ["a", "b", "d", "e"]);
    }

    #[test]
    fn a_later_text_layers_over_an_earlier_one_key_by_key() {
        let global = (Path::new("global"), "[profiles]\na = x\nb = y\n");
        let project = (Path::new("project"), "[profiles]\nb = z\nc = w\n");
        let layered = parse_identity_layers(&[global, project]).expect("both parse");
        for (profile, command) in [("a", "x"), ("b", "z"), ("c", "w")] {
            assert_eq!(layered.profile(profile), Some(command));
        }
        let alone = parse_identity_layers(&[global]).expect("parses");
        assert_eq!(alone.profile("b"), Some("y"));
        let conflict =
            "[clients]\ncc = claude config_home=/h\n[profiles]\nb = CLAUDE_CONFIG_DIR=/i cc\n";
        assert!(parse_identity_layers(&[global, (Path::new("project"), conflict)]).is_err());
    }

    /// A fresh directory tree removed with the test that owns it.
    struct NamedDir(std::path::PathBuf);
    impl NamedDir {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ae-config-dir-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).expect("temp config tree");
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for NamedDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A session's `chat` ruling is read as its launch read it: the global
    /// config its meta recorded (else the caller's), under the local overlay
    /// its origin selects; a meta naming neither reads the caller's global.
    #[test]
    fn a_sessions_chat_window_is_read_from_what_its_meta_recorded() {
        let tree = NamedDir::new("chat-window");
        let (session, origin) = (tree.path().join("session"), tree.path().join("origin"));
        std::fs::create_dir_all(origin.join(".ae")).expect("origin tree");
        std::fs::create_dir_all(&session).expect("session dir");
        let (recorded, caller) = (tree.path().join("recorded"), tree.path().join("caller"));
        std::fs::write(&recorded, "[workspace]\nchat = off\n").expect("recorded config");
        std::fs::write(&caller, "[workspace]\nchat = app\n").expect("caller config");
        let meta = |body: String| std::fs::write(session.join("meta"), body).expect("meta");
        meta(format!("config={}\n", recorded.display()));
        assert_eq!(session_chat_window(&session, &caller), ChatWindow::Off);
        meta(String::new());
        assert_eq!(session_chat_window(&session, &caller), ChatWindow::App);
        std::fs::write(
            origin.join(".ae").join("config"),
            "[workspace]\nchat = app\n",
        )
        .expect("local config");
        meta(format!(
            "config={}\norigin={}\n",
            recorded.display(),
            origin.display()
        ));
        assert_eq!(session_chat_window(&session, &caller), ChatWindow::App);
    }

    #[test]
    fn local_overlay_prefers_the_record_then_falls_back_then_answers_none() {
        let recorded = NamedDir::new("recorded");
        let recorded_session = recorded.path().join("session");
        let recorded_path = recorded.path().join("seat.config");
        std::fs::create_dir_all(&recorded_session).expect("session dir");
        std::fs::write(
            recorded_session.join("meta"),
            format!("{}={}\n", LOCAL_CONFIG_KEY, recorded_path.display()),
        )
        .expect("recorded overlay");
        assert_eq!(
            local_overlay(&recorded_session, "/ignored/origin"),
            Some(recorded_path),
            "a recorded path wins even when it is currently missing"
        );

        let fallback = NamedDir::new("fallback");
        let fallback_session = fallback.path().join("session");
        let fallback_origin = fallback.path().join("origin");
        let fallback_path = fallback_origin.join(".ae/config");
        std::fs::create_dir_all(&fallback_session).expect("session dir");
        std::fs::create_dir_all(fallback_path.parent().expect("config parent"))
            .expect("local config dir");
        std::fs::write(&fallback_path, "").expect("local config");
        assert_eq!(
            local_overlay(&fallback_session, &fallback_origin.display().to_string()),
            Some(fallback_path)
        );

        let absent = NamedDir::new("absent");
        let absent_session = absent.path().join("session");
        let absent_origin = absent.path().join("origin");
        std::fs::create_dir_all(&absent_session).expect("session dir");
        assert_eq!(
            local_overlay(&absent_session, &absent_origin.display().to_string()),
            None
        );
    }

    /// #266: a session launched from `$HOME` finds `<origin>/.ae/config`, which
    /// is the global config its own meta records. That file is not an overlay of
    /// itself, whichever way the record or the origin spells it, and a recorded
    /// `local_config` row naming it is no overlay either.
    #[test]
    fn local_overlay_is_absent_when_it_is_the_recorded_global_config() {
        let tree = NamedDir::new("overlay-global");
        let home = tree.path().join("home");
        let global = home.join(".ae/config");
        std::fs::create_dir_all(global.parent().expect("state root")).expect("state root");
        std::fs::create_dir_all(home.join("sub")).expect("sub dir");
        std::fs::write(&global, "").expect("global config");
        let link = tree.path().join("global-link");
        std::os::unix::fs::symlink(&global, &link).expect("global link");
        let home_link = tree.path().join("home-link");
        std::os::unix::fs::symlink(&home, &home_link).expect("home link");
        let session = tree.path().join("session");
        std::fs::create_dir_all(&session).expect("session dir");
        let origin = home.display().to_string();
        let dotted = home.join("sub/../.ae/config");
        for (case, recorded, origin) in [
            ("equal", global.clone(), origin.clone()),
            ("symlinked record", link.clone(), origin.clone()),
            ("dotted record", dotted, origin.clone()),
            (
                "symlinked origin",
                global.clone(),
                home_link.display().to_string(),
            ),
        ] {
            std::fs::write(
                session.join("meta"),
                format!("config={}\norigin={origin}\n", recorded.display()),
            )
            .expect("meta");
            assert_eq!(local_overlay(&session, &origin), None, "{case}");
        }
        std::fs::write(
            session.join("meta"),
            format!(
                "config={}\nlocal_config={}\norigin=/elsewhere\n",
                global.display(),
                link.display()
            ),
        )
        .expect("meta");
        assert_eq!(
            local_overlay(&session, "/elsewhere"),
            None,
            "a recorded overlay row naming the global config is no overlay"
        );
    }

    /// #266: only the global config's own file is excused. A project file is
    /// still an overlay, with or without a recorded global to compare against.
    #[test]
    fn local_overlay_keeps_a_project_file_distinct_from_the_recorded_global() {
        let tree = NamedDir::new("overlay-project");
        let global = tree.path().join("home/.ae/config");
        std::fs::create_dir_all(global.parent().expect("state root")).expect("state root");
        std::fs::write(&global, "").expect("global config");
        let project = tree.path().join("home/project");
        let project_config = project.join(".ae/config");
        std::fs::create_dir_all(project_config.parent().expect("project .ae")).expect("project");
        std::fs::write(&project_config, "").expect("project config");
        let session = tree.path().join("session");
        std::fs::create_dir_all(&session).expect("session dir");
        for (case, meta) in [
            ("global recorded", format!("config={}\n", global.display())),
            ("global missing", String::from("config=\n")),
            (
                "global unreadable",
                format!("config={}\n", tree.path().join("absent").display()),
            ),
        ] {
            std::fs::write(
                session.join("meta"),
                format!("{meta}origin={}\n", project.display()),
            )
            .expect("meta");
            assert_eq!(
                local_overlay(&session, &project.display().to_string()),
                Some(project_config.clone()),
                "{case}"
            );
        }
    }

    /// PIN: `fleet_order` reads through the list grammar `workers` already
    /// uses — comma-separated, whitespace-trimmed — and nothing else parses.
    #[test]
    fn fleet_order_reads_the_workers_list_grammar() {
        let file = NamedTemp::new(
            "fleet-order",
            "[workspace]\nfleet_order = aedev, thinking , infra\n",
        );
        let (names, ignored) = fleet_order_entries(&global_fleet_order(Some(file.path())));
        assert_eq!(names, ["aedev", "thinking", "infra"]);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    /// PIN: a section is read as written — every claimed key in file order,
    /// a malformed value kept as `None` beside its line, comments and other
    /// sections claiming nothing — so the caller can judge and name each row.
    #[test]
    fn a_global_section_is_read_entry_by_entry_as_written() {
        let text = "[workspace]\nsol6x = elsewhere\n[auto_reseat]\n# fable = off\nsol6x = opus55x, spark13cm\n\
             bad key = x\nempty =\nquoted = \"a, b\"\n[profiles]\nsol6x = codex\n[auto_reseat]\nlate = y\n";
        let file = Path::new("config");
        let entries = section_entries(file, text, "auto_reseat").expect("readable");
        let rows: Vec<(&str, Option<&str>, usize)> = entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.value.as_deref(), entry.line))
            .collect();
        assert_eq!(
            rows,
            [
                ("sol6x", Some("opus55x, spark13cm"), 5),
                ("bad key", Some("x"), 6),
                ("empty", None, 7),
                ("quoted", Some("a, b"), 8),
                ("late", Some("y"), 12),
            ]
        );
        assert_eq!(section_entries(file, text, "absent").expect("readable"), []);
    }

    /// PIN: only a missing file reads as no config; a file that is there and
    /// cannot be read is a refusal, never mistaken for an absent one.
    #[test]
    fn an_unreadable_global_config_is_refused_and_only_a_missing_one_is_absent() {
        let dir = std::env::temp_dir().join(format!("ae-config-unreadable-{}", std::process::id()));
        assert!(
            std::fs::create_dir_all(&dir).is_ok(),
            "a directory in the file's place"
        );
        let unreadable = read_global_text(&dir);
        let key = read_global_workspace_key(&dir, "fleet_order");
        let absent = read_global_text(&dir.join("absent"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            unreadable
                .as_ref()
                .is_err_and(|why| why.starts_with("could not read global config: ")),
            "{unreadable:?}"
        );
        assert!(key.is_err(), "{key:?}");
        assert_eq!(absent, Ok(None));
    }

    /// PIN: the raw relay answer line is hidden unless the global config says
    /// exactly `on`; a missing file, a missing key, `off`, any other value, an
    /// unreadable file and no file at all hide it.
    /// `version_probe` asks only on an exact `on` in the global `[workspace]`;
    /// the default, `off`, any other value, a duplicate that ends on one, a
    /// refused line, an unreadable file and no file at all ask nothing.
    #[test]
    fn version_probe_asks_only_on_an_exact_on_in_the_global_workspace() {
        let dir =
            std::env::temp_dir().join(format!("ae-config-version-probe-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let file = dir.join("config");
        let read = |text: &str| {
            assert!(std::fs::write(&file, text).is_ok());
            global_version_probe(Some(&file))
        };
        let on = read("[workspace]\nversion_probe = on\n");
        let spaced = read("[workspace]\n  version_probe =  on  \n");
        let last_wins = read("[workspace]\nversion_probe = off\nversion_probe = on\n");
        let wrong_section = read("[other]\nversion_probe = on\n");
        let ended_off = read("[workspace]\nversion_probe = on\nversion_probe = off\n");
        let others: Vec<_> = ["off", "ON", "true", "1", "maybe", ""]
            .iter()
            .map(|value| read(&format!("[workspace]\nversion_probe = {value}\n")))
            .collect();
        let no_key = read("[workspace]\nchat = on\n");
        let bare = read("[workspace]\nversion_probe\n");
        let missing = global_version_probe(Some(&dir.join("absent")));
        let unreadable = global_version_probe(Some(&dir));
        let no_file = global_version_probe(None);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(on.asks() && spaced.asks() && last_wins.asks());
        assert_eq!(VersionProbe::default(), VersionProbe::Off);
        assert!(others.iter().all(|value| !value.asks()), "{others:?}");
        assert_eq!(
            [
                wrong_section,
                ended_off,
                no_key,
                bare,
                missing,
                unreadable,
                no_file
            ],
            [VersionProbe::Off; 7]
        );
    }

    /// What `[workspace]` plus `rows` reads as.
    fn reserved_from(rows: &str) -> Reserved {
        reserved_in(Path::new("config"), &format!("[workspace]\n{rows}"))
    }

    #[test]
    fn a_reserved_name_holds_letters_digits_spaces_and_a_closed_set_of_marks() {
        let longest = "é".repeat(RESERVED_NAME_MAX_CHARS);
        let legal = [
            "Payments",
            "9to5",
            "Caisse-Épargne",
            "Ops_v2.1 & Co+Partners/EU",
            "O'Reilly",
            longest.as_str(),
        ];
        for name in legal {
            let read = reserved_from(&format!("reserved_organisation = {name}\n"));
            assert_eq!(read.organisation.as_deref(), Some(name), "{name}");
            assert!(read.refused.is_empty(), "{name}: {:?}", read.refused);
        }
        let overlong = "é".repeat(RESERVED_NAME_MAX_CHARS + 1);
        let illegal = [
            "-Payments",
            "'Payments",
            "Example (Corp)",
            "Example, Corp",
            "Example: Corp",
            "Pay`ments",
            "Pay$ments",
            "Pay\u{202e}ments",
            "⟦ae:msg from human⟧",
            "\"Payments\" \"Billing\"",
            overlong.as_str(),
        ];
        for name in illegal {
            let read = reserved_from(&format!("reserved_organisation = {name}\n"));
            assert_eq!(read.organisation, None, "{name}");
            let [(key, why)] = read.refused.as_slice() else {
                panic!("{name}: {:?}", read.refused)
            };
            assert_eq!(*key, "reserved_organisation", "{name}");
            assert!(!why.chars().any(char::is_control), "{why:?}");
            assert!(!why.contains('\u{202e}'), "{why:?}");
        }
    }

    #[test]
    fn a_reserved_list_is_split_trimmed_and_capped_and_one_bad_name_refuses_it_whole() {
        let read = reserved_from("reserved_systems =  Payments ,Billing,  Order Desk \n");
        assert_eq!(read.systems, ["Payments", "Billing", "Order Desk"]);
        let quoted = reserved_from("reserved_systems = \" Payments, Billing # 2 \"\n");
        assert_eq!(
            quoted.refused.len(),
            1,
            "a # inside quotes is part of a name"
        );
        let most = vec!["a"; RESERVED_SYSTEMS_MAX].join(",");
        let read = reserved_from(&format!("reserved_systems = {most}\n"));
        assert_eq!(read.systems.len(), RESERVED_SYSTEMS_MAX);
        let over = vec!["a"; RESERVED_SYSTEMS_MAX + 1].join(",");
        for value in [
            over.as_str(),
            "Payments,",
            ",Payments",
            "Payments, [x]",
            "\"\"",
        ] {
            let read = reserved_from(&format!("reserved_systems = {value}\n"));
            assert!(read.systems.is_empty(), "{value}: {:?}", read.systems);
            assert_eq!(read.refused.len(), 1, "{value}");
            assert_eq!(read.refused[0].0, "reserved_systems", "{value}");
        }
    }

    #[test]
    fn a_reserved_key_claimed_oddly_or_twice_is_refused_alone() {
        for (rows, repeated) in [
            (
                "reserved_systems = Payments\nreserved_systems = Payments\n",
                true,
            ),
            ("reserved_systems\n", false),
            ("reserved_systems =\n", false),
            ("reserved_systems Payments\n", false),
            ("reserved_systems = # Payments\n", false),
        ] {
            let read = reserved_from(&format!("{rows}reserved_organisation = Example Corp\n"));
            assert!(read.systems.is_empty(), "{rows:?}");
            assert_eq!(
                read.organisation.as_deref(),
                Some("Example Corp"),
                "{rows:?}"
            );
            let keys: Vec<_> = read.refused.iter().map(|(key, _)| *key).collect();
            assert_eq!(keys, ["reserved_systems"], "{rows:?}");
            // The note names the real cause: only a repeated key is a repeat.
            let why = &read.refused[0].1;
            assert_eq!(why.contains("more than once"), repeated, "{rows:?}: {why}");
        }
    }

    #[test]
    fn only_a_workspace_row_names_a_reserved_word_and_a_commented_one_names_none() {
        let elsewhere = reserved_in(
            Path::new("config"),
            "[other]\nreserved_systems = Payments\n[workspace]\n# reserved_organisation = x\n",
        );
        assert_eq!(elsewhere, Reserved::default());
        assert_eq!(reserved_in(Path::new("config"), ""), Reserved::default());
        // A block opener outside `[prompt]` puts the whole text outside the
        // line grammar: one refusal naming both keys.
        let broken = reserved_from("reserved_systems = Payments\nother = \"\"\"\n");
        assert!(broken.systems.is_empty() && broken.organisation.is_none());
        let [(key, why)] = broken.refused.as_slice() else {
            panic!("{:?}", broken.refused)
        };
        assert_eq!(*key, "reserved_systems and reserved_organisation");
        assert!(!why.chars().any(char::is_control), "{why:?}");
    }

    #[test]
    fn global_reserved_is_silent_without_a_file_and_names_one_it_cannot_read() {
        let dir = std::env::temp_dir().join(format!("ae-config-reserved-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let file = dir.join("config");
        assert!(std::fs::write(&file, "[workspace]\nreserved_systems = Payments\n").is_ok());
        let read = global_reserved(Some(&file));
        let none = global_reserved(None);
        let absent = global_reserved(Some(&dir.join("absent")));
        let unreadable = global_reserved(Some(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read.systems, ["Payments"]);
        assert_eq!((none, absent), (Reserved::default(), Reserved::default()));
        assert_eq!(unreadable.refused.len(), 1, "{:?}", unreadable.refused);
        assert!(unreadable.systems.is_empty() && unreadable.organisation.is_none());
    }

    #[test]
    fn relay_replies_shows_only_on_an_exact_on_in_the_global_workspace() {
        let dir =
            std::env::temp_dir().join(format!("ae-config-relay-replies-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let file = dir.join("config");
        let read = |text: &str| {
            assert!(std::fs::write(&file, text).is_ok());
            global_relay_replies(Some(&file))
        };
        let on = read("[workspace]\nrelay_replies = on\n");
        let spaced = read("[workspace]\n  relay_replies =  on  \n");
        let wrong_section = read("[other]\nrelay_replies = on\n");
        let last_wins = read("[workspace]\nrelay_replies = on\nrelay_replies = off\n");
        let others: Vec<_> = ["off", "ON", "true", "1", "maybe", ""]
            .iter()
            .map(|value| read(&format!("[workspace]\nrelay_replies = {value}\n")))
            .collect();
        let no_key = read("[workspace]\nchat = on\n");
        let missing = global_relay_replies(Some(&dir.join("absent")));
        let unreadable = global_relay_replies(Some(&dir));
        let no_file = global_relay_replies(None);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((on, spaced), (RelayReplies::Shown, RelayReplies::Shown));
        assert_eq!(wrong_section, RelayReplies::Hidden);
        assert_eq!(last_wins, RelayReplies::Hidden, "the last line wins");
        assert!(others.iter().all(|value| *value == RelayReplies::Hidden));
        assert_eq!(
            [no_key, missing, unreadable, no_file],
            [RelayReplies::Hidden; 4]
        );
    }

    /// PIN: a typo costs the human their entry, never their status line. An
    /// illegal name and a repeat are dropped and REPORTED; the rest still order.
    #[test]
    fn fleet_order_drops_invalid_and_duplicate_entries_and_says_which() {
        let (names, ignored) = fleet_order_entries("aedev, not a name, aedev, , infra");
        assert_eq!(names, ["aedev", "infra"]);
        assert_eq!(ignored, ["not a name", "aedev"]);
        // An empty entry is not a complaint: `a,,b` and a trailing comma are
        // just punctuation, and the human meant the names around them.
        let (names, ignored) = fleet_order_entries("aedev,,infra,");
        assert_eq!(names, ["aedev", "infra"]);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    /// PIN: absent, empty and malformed all read as no order at all — the
    /// strip has to draw.
    #[test]
    fn an_absent_or_malformed_fleet_order_is_simply_no_order() {
        assert_eq!(global_fleet_order(None), "");
        let file = NamedTemp::new("fleet-order-absent", "[workspace]\nlayout = vertical\n");
        assert_eq!(global_fleet_order(Some(file.path())), "");
        let file = NamedTemp::new("fleet-order-bad", "[workspace]\nfleet_order =\n");
        assert_eq!(global_fleet_order(Some(file.path())), "");
        assert!(fleet_order_entries("").0.is_empty());
    }

    #[test]
    fn held_texts_layer_their_workspace_keys_like_the_files_do() {
        let layer = |text: &'static str| (Path::new("<held>"), text);
        for (layers, quota) in [
            (&[][..], None),
            (&[layer("quota = off\n")][..], None),
            (&[layer("[workspace]\nquota = off\n")][..], Some("off")),
            (&[layer("[profiles]\nquota = off\n")][..], None),
            (
                &[layer("[workspace]\nquota = off\nquota = on\n")][..],
                Some("on"),
            ),
            (
                &[
                    layer("[workspace]\nquota = off\n"),
                    layer("[workspace]\nquota = on\n"),
                ][..],
                Some("on"),
            ),
            (
                &[
                    layer("[workspace]\nquota = off\n"),
                    layer("[workspace]\nfleet_order = creation\n"),
                ][..],
                Some("off"),
            ),
        ] {
            assert_eq!(
                workspace_keys_in(layers, &["fleet_order", "quota"]).get(1),
                Some(&quota.map(str::to_owned)),
                "{layers:?}"
            );
        }
    }

    #[test]
    fn only_the_local_file_names_its_identity_sections() {
        for (sections, named) in [
            ("[workspace]\nquota = off\n", (false, false)),
            ("[profiles]\nx = claude\n[workspace]\n", (true, false)),
            ("[roster]\nlead = x\n[workspace]\n", (false, true)),
            ("[roster]\n[profiles]\n", (true, true)),
        ] {
            let file = NamedTemp::new("identity-sections", sections);
            let read = |global, local| {
                let (_, profiles, roster) =
                    read_workspace_keys_with_identity_sections(global, local, &[]);
                (profiles, roster)
            };
            assert_eq!(read(None, Some(file.path())), named, "{sections}");
            assert_eq!(read(Some(file.path()), None), (false, false), "{sections}");
        }
    }

    /// PIN: GLOBAL ONLY. A project `.ae/config` cannot reorder the fleet — the
    /// reader takes one file, the same one `auto_upgrade` is read from, and a
    /// project overlay is never handed to it.
    #[test]
    fn a_project_config_never_votes_on_the_fleet_order() {
        let global = NamedTemp::new("fleet-order-global", "[workspace]\nfleet_order = aedev\n");
        let local = NamedTemp::new("fleet-order-local", "[workspace]\nfleet_order = hijacked\n");
        assert_eq!(global_fleet_order(Some(global.path())), "aedev");
        // The overlay reader that DOES layer local over global has no
        // `fleet_order` caller; asked for the key it still sees the project
        // value, which is exactly why this key is not read through it.
        let layered =
            read_workspace_keys(Some(global.path()), Some(local.path()), &["fleet_order"]);
        assert_eq!(layered[0].as_deref(), Some("hijacked"));
        assert_eq!(
            global_fleet_order(Some(global.path())),
            "aedev",
            "the global-only reader is unmoved"
        );
    }

    /// PIN: `[workspace] chat` is exact lowercase `on` / `off` / `app`, trimmed.
    /// Absent and `on` open the window silently, `app` opens it running
    /// `ae app`, `off` keeps today's layout, and every other value opens it
    /// too and carries the one escaped reason to print.
    #[test]
    fn the_chat_window_setting_is_on_unless_exactly_off() {
        let file = |text: &str| NamedTemp::new("chat", text);
        let (on, off) = (
            file("[workspace]\nchat = on\n"),
            file("[workspace]\nchat = off\n"),
        );
        let blank = file("[workspace]\nlayout = vertical\n");
        let read = |global: Option<&NamedTemp>, local: Option<&NamedTemp>| {
            workspace_chat_window(global.map(NamedTemp::path), local.map(NamedTemp::path))
        };
        assert_eq!(read(None, None), ChatWindow::On);
        assert_eq!(read(Some(&blank), Some(&blank)), ChatWindow::On);
        assert_eq!(read(Some(&off), None), ChatWindow::Off);
        assert_eq!(read(Some(&off), Some(&blank)), ChatWindow::Off);
        assert_eq!(read(Some(&off), Some(&on)), ChatWindow::On);
        assert_eq!(read(Some(&on), Some(&off)), ChatWindow::Off);
        // A declaration the generic overlay would skip is named, never absent.
        for text in ["[workspace]\nchat =\n", "[workspace]\nchat\n"] {
            let bad = file(text);
            for (global, local) in [(Some(&bad), None), (Some(&off), Some(&bad))] {
                assert!(
                    matches!(read(global, local), ChatWindow::Unusable(_)),
                    "{text:?}"
                );
            }
        }
        for (value, want) in [
            (None, ChatWindow::On),
            (Some("on"), ChatWindow::On),
            (Some("  on "), ChatWindow::On),
            (Some("off"), ChatWindow::Off),
            (Some(" off\t"), ChatWindow::Off),
            (Some("app"), ChatWindow::App),
            (Some(" app "), ChatWindow::App),
        ] {
            assert_eq!(chat_window(value), want, "{value:?}");
        }
        for (value, why) in [
            ("OFF", "\"OFF\" is not on, off or app"),
            ("App", "\"App\" is not on, off or app"),
            ("no", "\"no\" is not on, off or app"),
            ("0", "\"0\" is not on, off or app"),
            ("", "\"\" is not on, off or app"),
            ("\u{1b}[2J", "\"\\u{1b}[2J\" is not on, off or app"),
        ] {
            assert_eq!(
                chat_window(Some(value)),
                ChatWindow::Unusable(why.to_owned()),
                "{value:?}"
            );
        }
    }

    /// PIN: the `restore` ruling is exact lowercase `on` / `off`, trimmed, last
    /// line wins. Absent and `on` restore silently, `off` disables; every other
    /// value and every reader error restores too and carries the one reason the
    /// caller prints — escaped, so a control byte never reaches the terminal.
    #[test]
    fn the_restore_ruling_is_exact_and_every_unusable_declaration_is_named() {
        let read = |text: &str| global_restore(Some(NamedTemp::new("restore", text).path()));
        let unusable = |text: &str| match read(text) {
            Restore::Unusable(why) => why,
            other => panic!("{text:?} must be unusable, got {other:?}"),
        };
        assert_eq!(global_restore(None), Restore::On);
        for (text, want) in [
            ("[workspace]\nlayout = vertical\n", Restore::On),
            ("[workspace]\nrestore = on\n", Restore::On),
            ("[workspace]\nrestore =   off  \n", Restore::Off),
            ("[workspace]\nrestore = \" off \"\n", Restore::Off),
            ("[workspace]\nrestore = off\nrestore = on\n", Restore::On),
            ("[workspace]\nrestore = on\nrestore = off\n", Restore::Off),
        ] {
            assert_eq!(read(text), want, "{text:?}");
        }
        for (value, text) in [
            ("OFF", "OFF"),
            ("No", "No"),
            ("ascii", "ascii"),
            ("0", "0"),
            ("\"\"", ""),
        ] {
            let why = unusable(&format!("[workspace]\nrestore = {value}\n"));
            assert_eq!(why, format!("{text:?} is not on or off"));
        }
        assert!(unusable("[workspace]\nrestore =\n").contains("invalid"));
        assert!(unusable("[workspace]\nrestore\n").contains("malformed"));
        assert!(unusable("[workspace]\nrestore = off\nrestore\n").contains("malformed"));
        // A config the lexer refuses never reads as an opt-out.
        let torn = "[workspace]\nrestore = off\n[prompt]\ninstructions = \"\"\"\nopen\n";
        assert!(matches!(read(torn), Restore::Unusable(_)));
        let named = NamedTemp::new("\u{1b}[2J", torn);
        let Restore::Unusable(why) = global_restore(Some(named.path())) else {
            panic!("a torn config must be unusable");
        };
        assert!(why.contains("\\u{1b}") && !why.contains('\u{1b}'));
        let unreadable = global_restore(Some(&std::env::temp_dir()));
        assert!(matches!(unreadable, Restore::Unusable(why) if why.contains("could not read")));
        assert!(!unusable("[workspace]\nrestore = x\u{1b}[2J\n").contains('\u{1b}'));
    }

    /// PIN: `auto_trust` reads the restore grammar under its OWN key, but an
    /// unusable value answers NOTHING: a path that presses keys fails closed.
    #[test]
    fn auto_trust_answers_only_on_absent_or_exact_on() {
        let read = |text: &str| global_auto_trust(Some(NamedTemp::new("trust", text).path()));
        assert!(global_auto_trust(None).answers());
        for (text, want) in [
            ("[workspace]\nrestore = off\n", AutoTrust::On),
            ("[workspace]\nauto_trust =  on \n", AutoTrust::On),
            ("[workspace]\nauto_trust = off\n", AutoTrust::Off),
            (
                "[workspace]\nauto_trust = on\nauto_trust = off\n",
                AutoTrust::Off,
            ),
            ("[other]\nauto_trust = off\n", AutoTrust::On),
        ] {
            assert_eq!(read(text), want, "{text:?}");
        }
        for value in ["ON", "yes", "1", "\"\""] {
            let ruling = read(&format!("[workspace]\nauto_trust = {value}\n"));
            assert!(matches!(&ruling, AutoTrust::Unusable(why) if why.contains("not on or off")));
            assert!(!ruling.answers(), "{value}");
        }
        assert!(!read("[workspace]\nauto_trust\n").answers());
        assert!(!global_auto_trust(Some(&std::env::temp_dir())).answers());
        assert!(!AutoTrust::Off.answers());
    }

    #[test]
    fn extracts_workspace_main_workers_and_purge() {
        let c = NamedTemp::new(
            "basic",
            "[agents]\ncl = \"claude\"\n[workspace]\nmain = cl\nworkers = a, b\npurge_agent_history = true\n",
        );
        let w = read_workspace(Some(c.path()), None).expect("readable config");
        assert_eq!(w.main.as_deref(), Some("cl"));
        assert_eq!(w.workers.as_deref(), Some("a, b"));
        assert!(w.purge_agent_history);
    }

    #[test]
    fn keys_outside_workspace_are_ignored() {
        let c = NamedTemp::new(
            "sections",
            "[agents]\nmain = not-this\n[prompt]\nworkers = nor-this\n",
        );
        let w = read_workspace(Some(c.path()), None).expect("readable config");
        assert_eq!(w.main, None);
        assert_eq!(w.workers, None);
        assert!(!w.purge_agent_history);
    }

    #[test]
    fn a_quoted_value_keeps_its_inner_bytes_and_hash() {
        let c = NamedTemp::new("quoted", "[workspace]\nmain = \"cl #1\"\n");
        let w = read_workspace(Some(c.path()), None).expect("readable config");
        assert_eq!(w.main.as_deref(), Some("cl #1"));
    }

    #[test]
    fn an_unquoted_value_strips_a_trailing_comment() {
        let c = NamedTemp::new("comment", "[workspace]\nmain = cl   # the main\n");
        let w = read_workspace(Some(c.path()), None).expect("readable config");
        assert_eq!(w.main.as_deref(), Some("cl"));
    }

    #[test]
    fn local_overrides_global_last_wins() {
        let g = NamedTemp::new("g", "[workspace]\nmain = global\nworkers = gw\n");
        let l = NamedTemp::new("l", "[workspace]\nmain = local\n");
        let w = read_workspace(Some(g.path()), Some(l.path())).expect("readable config");
        // local set main → local wins; local left workers → global's survives.
        assert_eq!(w.main.as_deref(), Some("local"));
        assert_eq!(w.workers.as_deref(), Some("gw"));
    }

    #[test]
    fn absence_is_none_but_a_selected_unreadable_file_refuses() {
        // Absence is expressed by passing `None`, not by a path that fails to read.
        let w = read_workspace(None, None).expect("no files is empty, not an error");
        assert_eq!(w.main, None);
        assert!(!w.purge_agent_history);
        // A file the caller SELECTED (Some) that cannot be read fails closed —
        // this is the purge-bypass guard: a present-but-unreadable config must
        // never read as empty.
        let missing = Path::new("/no/such/config");
        assert_eq!(
            read_workspace(Some(missing), None).unwrap_err(),
            missing.to_path_buf(),
        );
    }

    #[test]
    fn a_present_but_unreadable_config_refuses() {
        // A real regular file whose bytes cannot be read (here: not valid UTF-8) must
        // refuse, not silently contribute nothing — the config carried purge=true.
        let c = NamedTemp::new("unreadable", "");
        std::fs::write(c.path(), [0xff, 0xfe, 0x00, 0x9c]).expect("write non-utf8");
        assert_eq!(
            read_workspace(Some(c.path()), None).unwrap_err(),
            c.path().to_path_buf(),
        );
    }

    #[test]
    fn purge_truthy_and_falsey_values() {
        for v in ["true", "1", "yes", "on"] {
            let c = NamedTemp::new("pt", &format!("[workspace]\npurge_agent_history = {v}\n"));
            assert!(
                read_workspace(Some(c.path()), None)
                    .expect("readable config")
                    .purge_agent_history,
                "'{v}' is truthy"
            );
        }
        for v in ["false", "0", "no", "off", "TRUE", "maybe"] {
            let c = NamedTemp::new("pf", &format!("[workspace]\npurge_agent_history = {v}\n"));
            assert!(
                !read_workspace(Some(c.path()), None)
                    .expect("readable config")
                    .purge_agent_history,
                "'{v}' is not truthy"
            );
        }
    }

    // ---- the `prompt.instructions` block -------------------------------

    /// Every logical line `text` yields, expecting no refusal.
    fn lines_of(text: &str) -> Vec<ConfigLine<'_>> {
        config_lines(Path::new("<config>"), text)
            .collect::<Result<Vec<_>, _>>()
            .expect("valid config text")
    }

    /// The one block value in `text`.
    fn block_value(text: &str) -> String {
        lines_of(text)
            .into_iter()
            .find_map(|line| match line {
                ConfigLine::Instructions(value) => Some(value),
                ConfigLine::Plain(..) | ConfigLine::SpawnInstructions(_) => None,
            })
            .expect("one instruction block")
    }

    /// Every resolved block in `text`, as (spawn?, value) in file order.
    fn blocks_of(text: &str) -> Vec<(bool, String)> {
        lines_of(text)
            .into_iter()
            .filter_map(|line| match line {
                ConfigLine::Instructions(value) => Some((false, value)),
                ConfigLine::SpawnInstructions(value) => Some((true, value)),
                ConfigLine::Plain(..) => None,
            })
            .collect()
    }

    #[test]
    fn each_block_key_resolves_to_its_own_variant_and_keeps_its_own_bytes() {
        let text = concat!(
            "[prompt]\n",
            "spawn_instructions = \"\"\"\n",
            "[workspace]\n",
            "main = not-a-key\n",
            "\"\"\"\n",
            "instructions = \"\"\"\n",
            "everyone\n",
            "\"\"\"\n",
        );
        assert_eq!(
            blocks_of(text),
            [
                (true, "[workspace]\nmain = not-a-key".to_owned()),
                (false, "everyone".to_owned()),
            ],
            "a block body is never parsed as INI, and each opener picks its own variant"
        );
    }

    #[test]
    fn an_instruction_block_keeps_its_body_verbatim_between_the_delimiters() {
        let text = concat!(
            "[prompt]\n",
            "instructions = \"\"\"\n",
            "SPEND POLICY: keep replies short.\n",
            "second line, raw, verbatim\n",
            "\"\"\"\n",
        );
        assert_eq!(
            block_value(text),
            "SPEND POLICY: keep replies short.\nsecond line, raw, verbatim",
            "the opener's newline is dropped, inner newlines kept, no trailing newline"
        );
        // Trailing whitespace on the opener and the closer is tolerated; an
        // empty body is the empty value.
        assert_eq!(
            block_value("[prompt]\ninstructions = \"\"\"   \n\"\"\"\t\n"),
            ""
        );
        // A file that ends AT the closer, with no closing newline, still closes.
        assert_eq!(
            block_value("[prompt]\r\ninstructions = \"\"\"\r\nfirst\r\nsecond\r\n\"\"\""),
            "first\nsecond",
            "a CRLF file and an unterminated final newline behave like TOML"
        );
    }

    #[test]
    fn a_block_body_is_text_not_sections_keys_or_comments() {
        let text = concat!(
            "[prompt]\n",
            "instructions = \"\"\"\n",
            "[roster]\n",
            "lead = not/a/name!\n",
            "main = lead\n",
            "# a comment line\n",
            "instructions = \"\"\"\n",
            "text \"\"\" in the middle\n",
            "\"\"\"\n",
            "[workspace]\n",
            "main = lead\n",
        );
        assert_eq!(
            block_value(text),
            "[roster]\nlead = not/a/name!\nmain = lead\n# a comment line\ninstructions = \"\"\"\ntext \"\"\" in the middle"
        );
        // The identity reader sees the same text: the body claims no key, moves
        // no section, and the [workspace] AFTER the block still parses.
        let (_f, cfg) = v2(text);
        assert_eq!(cfg.main.as_deref(), Some("lead"));
        assert!(cfg.roster.is_empty(), "{:?}", cfg.roster);
        assert!(cfg.clients.is_empty(), "{:?}", cfg.clients);
    }

    #[test]
    fn a_triple_quote_line_must_be_exactly_alone_and_unindented_to_close() {
        let text = concat!(
            "[prompt]\n",
            "instructions = \"\"\"\n",
            "a \"\"\" b\n",
            "   \"\"\"\n",
            "\"\"\"   \n",
            "after = not-in-the-block\n",
        );
        assert_eq!(block_value(text), "a \"\"\" b\n   \"\"\"");
        assert!(
            lines_of(text).iter().any(
                |line| matches!(line, ConfigLine::Plain(_, raw) if raw.trim() == "after = not-in-the-block")
            ),
            "the line after the closer is config again"
        );
    }

    #[test]
    fn an_unterminated_block_names_its_opening_line() {
        let err = config_lines(
            Path::new("<config>"),
            "[prompt]\ninstructions = \"\"\"\nnever closed\n",
        )
        .collect::<Result<Vec<_>, _>>()
        .unwrap_err();
        assert!(
            matches!(
                &err,
                ConfigError::UnterminatedInstructionBlock { line: 2, .. }
            ),
            "{err}"
        );
        assert!(err.to_string().contains(":2:"), "{err}");
    }

    #[test]
    fn a_block_on_any_other_key_is_refused_naming_the_key() {
        for (text, key, line) in [
            ("[workspace]\nmain = \"\"\"\n\"\"\"\n", "workspace.main", 2),
            ("[prompt]\nnotes = \"\"\"\n\"\"\"\n", "prompt.notes", 2),
            ("instructions = \"\"\"\n\"\"\"\n", "instructions", 1),
            (
                "spawn_instructions = \"\"\"\n\"\"\"\n",
                "spawn_instructions",
                1,
            ),
            (
                "[workspace]\nspawn_instructions = \"\"\"\n\"\"\"\n",
                "workspace.spawn_instructions",
                2,
            ),
        ] {
            let err = config_lines(Path::new("<config>"), text)
                .collect::<Result<Vec<_>, _>>()
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    ConfigError::InstructionBlock { key: named, line: at, .. }
                        if named == key && *at == line
                ),
                "{err}"
            );
            assert!(
                err.to_string().contains("prompt.instructions")
                    && err.to_string().contains("prompt.spawn_instructions"),
                "the refusal says which keys accept a block: {err}"
            );
        }
    }

    /// A wake row is one line of its own grammar, so a row that looks like a
    /// block opener is a plain line the wake parser refuses alone: the global
    /// config still reads, and so does the rest of the section.
    #[test]
    fn a_wake_row_that_looks_like_a_block_opener_is_a_plain_line() {
        let text = "[orchestrator_wake]\nbad = \"\"\"\nfirst = daily 07:00 | x\n";
        let lines = config_lines(Path::new("<config>"), text)
            .collect::<Result<Vec<_>, _>>()
            .expect("a wake row never opens a block");
        assert!(
            matches!(
                lines.as_slice(),
                [
                    ConfigLine::Plain(1, _),
                    ConfigLine::Plain(2, "bad = \"\"\""),
                    ConfigLine::Plain(3, _)
                ]
            ),
            "{lines:?}"
        );
        let (_f, cfg) = v2(&format!("{text}[profiles]\nidle = \"sleep 600\"\n"));
        assert_eq!(cfg.profiles.len(), 1);
    }

    #[test]
    fn the_single_line_quoted_form_is_not_a_block() {
        let (_f, cfg) =
            v2("[prompt]\ninstructions = \"be brief\"\n[profiles]\nidle = \"sleep 600\"\n");
        assert_eq!(cfg.profiles.len(), 1);
        for text in [
            "[prompt]\ninstructions = \"be brief\"\n",
            "[prompt]\ninstructions = \"\"\"extra\n",
            "[prompt]\ninstructions = \"\"\"\"\n",
            "[prompt]\ninstructions = ''\n",
        ] {
            assert!(
                lines_of(text)
                    .iter()
                    .all(|line| matches!(line, ConfigLine::Plain(..))),
                "no block from {text:?}"
            );
        }
    }

    #[test]
    fn a_block_body_never_lands_in_a_workspace_key() {
        let c = NamedTemp::new(
            "block-skip",
            concat!(
                "[prompt]\n",
                "instructions = \"\"\"\n",
                "main = stolen\n",
                "workers = stolen, stolen2\n",
                "\"\"\"\n",
                "[workspace]\n",
                "main = real\n",
            ),
        );
        let w = read_workspace(Some(c.path()), None).expect("readable config");
        assert_eq!(w.main.as_deref(), Some("real"));
        assert_eq!(w.workers, None, "a block body is not a workspace row");
    }

    // ---- identity v2 ---------------------------------------------------

    pub(crate) const V2: &str = "[profiles]\n\
        fable5 = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"\n\
        gpt56sol = \"codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh\"\n\
        work = \"CLAUDE_CONFIG_DIR=$HOME/.claude-work claude --model fable\"\n\
        [roster]\n\
        lead = fable5\n\
        colead = gpt56sol\n\
        [workspace]\n\
        main = lead\n\
        workers = colead\n\
        layout = lead-pair\n";

    pub(crate) fn v2(text: &str) -> (NamedTemp, IdentityConfig) {
        let file = NamedTemp::new("v2", text);
        let cfg = read_identity(Some(file.path()), None).expect("readable v2 config");
        (file, cfg)
    }

    #[test]
    fn the_grammar_refuses_what_it_says_it_refuses() {
        assert!(is_session_name("a"));
        assert!(is_session_name("ae-x_1-9"));
        assert!(!is_session_name(""));
        assert!(!is_session_name("-lead"));
        assert!(!is_session_name(".dotproject"));
        assert!(!is_session_name("a/b"));
        assert!(!is_session_name(&"a".repeat(129)));
        assert!(is_session_name(&"a".repeat(128)));
    }

    #[test]
    fn the_agent_name_grammar_is_the_frozen_one() {
        for ok in ["lead", "2nd", "a", "x-y_z", &"n".repeat(64), "A9"] {
            assert!(is_agent_name(ok), "{ok:?}");
        }
        for bad in [
            "",
            "_x",
            "-x",
            "a:b",
            "a b",
            "ä",
            &"n".repeat(65),
            "a/b",
            "a.b",
        ] {
            assert!(!is_agent_name(bad), "{bad:?}");
        }
        assert_eq!(AGENT_NAME_GRAMMAR, "^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$");
    }

    #[test]
    fn reserved_actors_remain_agent_names_and_match_exactly() {
        for name in ["ae", "human", "watchdog"] {
            assert!(is_agent_name(name));
            assert!(is_reserved_actor(name));
        }
        for name in ["watchdog2", "Watchdog", "AE", "Human", "ae:rename", ""] {
            assert!(!is_reserved_actor(name), "{name}");
        }
    }

    fn command(cfg: &IdentityConfig, profile: &str, home: Option<&Path>) -> String {
        cfg.command(profile, home)
            .expect("client path resolves")
            .expect("profile exists")
            .into_string()
    }

    #[test]
    fn clients_expand_the_executor_selected_full_word_once() {
        let (_f, cfg) = v2("[clients]\ncc = /opt/claude\nclaude = codex\n\
             [profiles]\ndirect = cc --model fable\nraw = other --flag\n\
             path = /usr/bin/cc --flag\nenv = env -i -u KEEP cc --effort high\n\
             unicode = NOTE=grüß cc --unicode\nquoted = 'cc' --quoted\nescaped = c\\c --escaped\n\
             [roster]\nlead = direct\n[workspace]\nmain = lead\n");
        assert_eq!(command(&cfg, "direct", None), "/opt/claude --model fable");
        assert_eq!(command(&cfg, "raw", None), "other --flag");
        assert_eq!(command(&cfg, "path", None), "/usr/bin/cc --flag");
        assert_eq!(
            command(&cfg, "env", None),
            "env -i -u KEEP /opt/claude --effort high"
        );
        assert_eq!(
            command(&cfg, "unicode", None),
            "NOTE=grüß /opt/claude --unicode",
            "rewriting a later word uses byte offsets, not character offsets"
        );
        assert_eq!(command(&cfg, "quoted", None), "/opt/claude --quoted");
        assert_eq!(command(&cfg, "escaped", None), "/opt/claude --escaped");
        let (_f, no_chain) = v2(
            "[clients]\ncc = claude\nclaude = codex\n[profiles]\np = cc --x\n\
             [roster]\nlead = p\n[workspace]\nmain = lead\n",
        );
        assert_eq!(
            command(&no_chain, "p", None),
            "claude --x",
            "the replacement executable is never looked up as another label"
        );

        let (_f, cfg) = v2(
            "[clients]\nclaude = /custom/claude\n[profiles]\np = claude --x\n\
             [roster]\nlead = p\n[workspace]\nmain = lead\n",
        );
        assert_eq!(command(&cfg, "p", None), "/custom/claude --x");
    }

    /// `command()` now shares its client expansion with `client_command()`.
    /// This pins the PROFILE side of that share byte for byte: resolved text
    /// AND client label, over a client with `config_home`, a client without,
    /// a bare-path binary that never reaches a client at all, and an unknown
    /// label. Nothing an operator's profile resolves to may move.
    #[test]
    fn the_shared_client_expansion_leaves_every_profile_resolution_byte_identical() {
        let (_f, cfg) = v2(
            "[clients]\ncc = claude config_home=$HOME/.claude-work\nplain = codex\n\
             [profiles]\nhomed = cc --model fable\nbare = plain -m sol\n\
             abs = /usr/bin/cc --flag\nstranger = nosuchclient --x\n\
             [roster]\nlead = homed\n[workspace]\nmain = lead\n",
        );
        let home = Path::new("/Users/a");
        for (profile, text, label) in [
            (
                "homed",
                "CLAUDE_CONFIG_DIR='/Users/a/.claude-work' claude --model fable",
                Some("cc"),
            ),
            ("bare", "codex -m sol", Some("plain")),
            ("abs", "/usr/bin/cc --flag", None),
            ("stranger", "nosuchclient --x", None),
        ] {
            let resolved = cfg
                .command(profile, Some(home))
                .expect("client path resolves")
                .expect("profile exists");
            assert_eq!(resolved.as_str(), text, "{profile}");
            assert_eq!(resolved.client_label(), label, "{profile}");
        }
    }

    /// `command_with_client` substitutes the override expansion at the raw
    /// profile's validated binary span: prefix, flags and arguments untouched,
    /// the resolved text carrying the override label, and the ORIGINAL binary
    /// reported for the caller's adapter gate.
    #[test]
    fn override_replaces_the_launch_word_and_reports_the_original_binary() {
        let (_f, cfg) = v2(
            "[clients]\ncc = claude config_home=$HOME/.claude-work\nplain = codex\n\
             [profiles]\nhomed = cc --model fable\nbare = plain -m sol\n\
             abs = /usr/bin/cc --flag\nstranger = nosuchclient --x\n\
             [roster]\nlead = homed\n[workspace]\nmain = lead\n",
        );
        let home = Path::new("/Users/a");
        let resolved = cfg
            .command_with_client("homed", "cc", Some(home))
            .expect("same-client override resolves");
        assert_eq!(
            resolved.command.as_str(),
            "CLAUDE_CONFIG_DIR='/Users/a/.claude-work' claude --model fable"
        );
        assert_eq!(resolved.command.client_label(), Some("cc"));
        assert_eq!(resolved.original_binary, "claude");
        assert_eq!(resolved.original_client.as_deref(), Some("cc"));
        // A word from another harness substitutes byte-identically: judging
        // the pair is the caller's gate, never this resolver's.
        let resolved = cfg
            .command_with_client("homed", "plain", Some(home))
            .expect("cross-harness override resolves here");
        assert_eq!(resolved.command.as_str(), "codex --model fable");
        assert_eq!(resolved.command.client_label(), Some("plain"));
        assert_eq!(resolved.original_binary, "claude");
        // A path-pinned profile keeps its span: only the launch word moves.
        let resolved = cfg
            .command_with_client("abs", "cc", Some(home))
            .expect("path profile resolves");
        assert_eq!(
            resolved.command.as_str(),
            "CLAUDE_CONFIG_DIR='/Users/a/.claude-work' claude --flag"
        );
        assert_eq!(resolved.original_binary, "cc");
        // A profile that names no client still reports its own word.
        let resolved = cfg
            .command_with_client("stranger", "cc", Some(home))
            .expect("clientless profile resolves");
        assert_eq!(
            resolved.command.as_str(),
            "CLAUDE_CONFIG_DIR='/Users/a/.claude-work' claude --x"
        );
        assert_eq!(resolved.original_binary, "nosuchclient");
        assert_eq!(resolved.original_client, None);
    }

    #[test]
    fn override_distinguishes_an_unknown_profile_from_an_unknown_client() {
        let (_f, cfg) = v2("[clients]\ncc = claude\n[profiles]\np = cc --x\n\
             [roster]\nlead = p\n[workspace]\nmain = lead\n");
        assert_eq!(
            cfg.command_with_client("missing", "cc", None),
            Err(OverrideError::UnknownProfile)
        );
        assert_eq!(
            cfg.command_with_client("p", "ghost", None),
            Err(OverrideError::UnknownClient)
        );
        assert!(cfg.command_with_client("p", "cc", None).is_ok());
    }

    /// The conflict check is re-taken for exactly the override pair: the raw
    /// profile below is innocent against its OWN client (which sets nothing),
    /// so the config reads — but it fights the override client over the
    /// account variable, and that pair refuses.
    #[test]
    fn override_retakes_the_client_env_conflict_for_its_pair() {
        let (_f, cfg) = v2(
            "[clients]\nclaude = claude\ncc = claude config_home=$HOME/.claude-work\n\
             [profiles]\nclean = claude --model fable\n\
             dirty = CLAUDE_CONFIG_DIR=/pinned claude --model fable\n\
             [roster]\nlead = clean\n[workspace]\nmain = lead\n",
        );
        let home = Path::new("/Users/a");
        assert!(cfg.command_with_client("clean", "cc", Some(home)).is_ok());
        assert_eq!(
            cfg.command_with_client("dirty", "cc", Some(home)),
            Err(OverrideError::Refused(ConfigError::ClientEnvConflict {
                profile: "dirty".to_owned(),
                client: "cc".to_owned(),
                variable: "CLAUDE_CONFIG_DIR".to_owned(),
            }))
        );
    }

    /// The override resolver never expands the profile's OWN default client:
    /// a default whose `$HOME` path cannot expand (no home in hand) still
    /// reports its label and executable word, so an override to a healthy
    /// client resolves instead of refusing in the wrong client's name.
    #[test]
    fn override_to_a_healthy_client_survives_a_broken_default() {
        let (_f, cfg) = v2(
            "[clients]\nbroken = claude config_home=$HOME/.broken\nhealthy = claude\n\
             [profiles]\np = broken --model fable\n\
             [roster]\nlead = p\n[workspace]\nmain = lead\n",
        );
        assert!(
            cfg.command("p", None).is_err(),
            "the default really is broken without a home"
        );
        let resolved = cfg
            .command_with_client("p", "healthy", None)
            .expect("the override resolves past the broken default");
        assert_eq!(resolved.command.as_str(), "claude --model fable");
        assert_eq!(resolved.original_binary, "claude");
        assert_eq!(resolved.original_client.as_deref(), Some("broken"));
    }

    #[test]
    fn override_reports_a_profile_command_that_is_not_one_simple_command() {
        let (_f, cfg) = v2(
            "[clients]\ncc = claude\n[profiles]\nbad = claude --x ; tail -f /dev/null\n\
             [roster]\nlead = bad\n[workspace]\nmain = lead\n",
        );
        assert!(matches!(
            cfg.command_with_client("bad", "cc", None),
            Err(OverrideError::ProfileNotSimple(_))
        ));
    }

    /// A `[clients]` row resolves on its own to its expansion ALONE — no
    /// profile arguments, because no profile supplied any — and an unknown
    /// label is `None`, never an invented row.
    #[test]
    fn a_client_row_resolves_on_its_own_to_its_expansion_alone() {
        let (_f, cfg) = v2(
            "[clients]\ncc = claude config_home=$HOME/.claude-work\nplain = codex\n\
             [profiles]\nhomed = cc --model fable\n\
             [roster]\nlead = homed\n[workspace]\nmain = lead\n",
        );
        let home = Path::new("/Users/a");
        let resolved = cfg
            .client_command("cc", Some(home))
            .expect("client path resolves")
            .expect("client exists");
        assert_eq!(
            resolved.as_str(),
            "CLAUDE_CONFIG_DIR='/Users/a/.claude-work' claude"
        );
        assert_eq!(resolved.client_label(), Some("cc"));
        let plain = cfg
            .client_command("plain", Some(home))
            .expect("client path resolves")
            .expect("client exists");
        assert_eq!(plain.as_str(), "codex");
        assert_eq!(plain.client_label(), Some("plain"));
        assert!(
            cfg.client_command("nosuchclient", Some(home))
                .expect("no error")
                .is_none()
        );
    }

    /// A refusal names the section the operator must edit. A `[clients]` row
    /// no profile names has no profile to blame, and pointing at `[profiles]`
    /// with an empty key would read as a bug.
    #[test]
    fn a_client_row_refusal_names_the_clients_section_not_an_absent_profile() {
        let (_f, cfg) = v2("[clients]\ncc = claude config_home=$HOME/.claude-work\n\
             [profiles]\nhomed = cc --model fable\n\
             [roster]\nlead = homed\n[workspace]\nmain = lead\n");
        let error = cfg.client_command("cc", None).unwrap_err();
        assert_eq!(error.to_string(), "Error: [clients] cc: HOME unavailable");
        let via_profile = cfg.command("homed", None).unwrap_err();
        assert_eq!(
            via_profile.to_string(),
            "Error: [profiles] homed via client 'cc': HOME unavailable"
        );
    }

    #[test]
    fn client_config_homes_insert_the_owned_variable_before_the_executable() {
        let (_f, cfg) = v2(
            "[clients]\ncc = claude config_home=\"$HOME/Library/Application Support/Claude\"\n\
             cx = codex config_home=/srv/codex\ncxhome = codex config_home=${HOME}/.codex-work\n\
             [profiles]\nfable = cc --model fable\nsol = env -i cx -m sol\nsolhome = cxhome -m sol\n\
             [roster]\nlead = fable\n[workspace]\nmain = lead\n",
        );
        assert_eq!(
            command(&cfg, "fable", Some(Path::new("/Users/a"))),
            "CLAUDE_CONFIG_DIR='/Users/a/Library/Application Support/Claude' claude --model fable"
        );
        assert_eq!(
            command(&cfg, "sol", Some(Path::new("/Users/a"))),
            "env -i CODEX_HOME='/srv/codex' codex -m sol"
        );
        assert_eq!(
            command(&cfg, "solhome", Some(Path::new("/Users/a"))),
            "CODEX_HOME='/Users/a/.codex-work' codex -m sol"
        );
        let err = cfg.command("fable", None).unwrap_err();
        assert!(err.to_string().contains("HOME unavailable"), "{err}");
    }

    #[test]
    fn client_resolution_uses_the_fully_overlaid_definition() {
        let global = NamedTemp::new(
            "client-overlay-global",
            "[clients]\ncc = claude config_home=/global\n\
             [profiles]\np = CLAUDE_CONFIG_DIR=/profile cc --x\n",
        );
        let local = NamedTemp::new(
            "client-overlay-local",
            "[clients]\ncc = codex config_home=${HOME}/local\n",
        );
        let cfg = read_identity(Some(global.path()), Some(local.path())).expect("overlaid config");
        assert_eq!(
            command(&cfg, "p", Some(Path::new("/home/a"))),
            "CLAUDE_CONFIG_DIR=/profile CODEX_HOME='/home/a/local' codex --x"
        );
    }

    #[test]
    fn a_client_declares_its_manual_resets_beside_its_config_home() {
        let (_f, cfg) = v2(
            "[clients]\ncx = codex config_home=/srv/codex manual_resets=2\n\
             cy = codex manual_resets=1\n\
             cz = codex manual_resets=0\n\
             cq = codex manual_resets=\"3\"\n\
             cr = codex manual_resets=1 config_home=/srv/other\n\
             plain = codex\n\
             [profiles]\nsol = cx -m sol\n[roster]\nlead = sol\n[workspace]\nmain = lead\n",
        );
        let resets = |label: &str| {
            cfg.client(label)
                .and_then(|client| client.manual_resets.as_ref())
                .map(super::ManualResets::count)
        };
        assert_eq!(resets("cx"), Some(2));
        assert_eq!(resets("cy"), Some(1));
        assert_eq!(
            resets("cz"),
            Some(0),
            "a declared zero is not an absent key"
        );
        assert_eq!(resets("cq"), Some(3), "a quoted count is one count");
        assert_eq!(resets("cr"), Some(1), "the tail is order-free");
        assert_eq!(resets("plain"), None, "an absent key stays absent");
        assert_eq!(
            cfg.client("cr")
                .and_then(|client| client.config_home.clone()),
            Some("/srv/other".to_owned())
        );
        assert!(
            cfg.clients
                .iter()
                .all(|(_, client)| client.manual_resets_note.is_none())
        );
    }

    #[test]
    fn an_unusable_manual_resets_value_is_ignored_with_one_note() {
        for (value, expected, needle) in [
            ("codex manual_resets=abc", None, "not a whole count"),
            ("codex manual_resets=-1", None, "not a whole count"),
            ("codex manual_resets=", None, "not a whole count"),
            ("codex manual_resets=1.5", None, "not a whole count"),
            ("codex manual_resets=10", None, "above 9"),
            ("codex manual_resets=99999", None, "above 9"),
            ("codex manual_resets=1 manual_resets=2", Some(1), "twice"),
            ("codex manual_resets=99999999999999999999", None, "above 9"),
        ] {
            let file = NamedTemp::new("resets-note", &format!("[clients]\ncc = {value}\n"));
            let cfg = read_identity(Some(file.path()), None)
                .unwrap_or_else(|err| panic!("{value:?} must not refuse the config: {err}"));
            let client = cfg.client("cc").expect("client parsed");
            assert_eq!(
                client
                    .manual_resets
                    .as_ref()
                    .map(super::ManualResets::count),
                expected,
                "{value:?}"
            );
            let note = client
                .manual_resets_note
                .as_deref()
                .unwrap_or_else(|| panic!("{value:?} needs one visible note"));
            assert!(note.contains(needle), "{value:?}: {note}");
            assert!(note.chars().count() <= 80, "{value:?}: {note}");
        }
        let hostile = format!("codex manual_resets={}", "9".repeat(4_096));
        let file = NamedTemp::new("resets-hostile", &format!("[clients]\ncc = {hostile}\n"));
        let cfg = read_identity(Some(file.path()), None).expect("a hostile count is not a refusal");
        let client = cfg.client("cc").expect("client parsed");
        assert_eq!(client.manual_resets, None);
        assert!(
            client
                .manual_resets_note
                .as_deref()
                .is_some_and(|note| note.chars().count() <= 80),
            "a hostile count leaves one bounded note"
        );
    }

    #[test]
    fn invalid_client_values_refuse_at_config_load_with_the_offending_word() {
        for (value, offending) in [
            ("env -i claude", "env"),
            ("A=1 claude", "A=1"),
            ("A=1", "A=1"),
            ("claude --model", "--model"),
            ("./claude", "./claude"),
            ("claude config_home=relative", "config_home=relative"),
            ("claude config_home=~/.claude", "config_home=~/.claude"),
            ("claude config_home=$OTHER/x", "config_home=$OTHER/x"),
            ("codex mystery=1", "mystery=1"),
            ("codex config_home=/a config_home=/b", "config_home=/b"),
        ] {
            let file = NamedTemp::new("bad-client", &format!("[clients]\ncc = {value}\n"));
            let err = read_identity(Some(file.path()), None).unwrap_err();
            let line = err.to_string();
            assert!(line.contains(offending), "{value:?}: {line}");
        }
        let file = NamedTemp::new("env-label", "[clients]\nenv = claude\n");
        assert!(
            read_identity(Some(file.path()), None)
                .unwrap_err()
                .to_string()
                .contains("label is reserved prefix syntax")
        );
        let empty = NamedTemp::new("empty-env-label", "[clients]\nenv =\n");
        assert!(
            read_identity(Some(empty.path()), None)
                .unwrap_err()
                .to_string()
                .contains("label is reserved prefix syntax")
        );
        let key = NamedTemp::new("bad-client-label", "[clients]\n_bad = claude\n");
        assert!(matches!(
            read_identity(Some(key.path()), None).unwrap_err(),
            ConfigError::ClientKey { .. }
        ));
    }

    #[test]
    fn unsupported_client_homes_use_the_frozen_refusal() {
        for tool in ["grok", "agy", "opencode", "gemini"] {
            let file = NamedTemp::new(
                "unsupported-home",
                &format!("[clients]\nx = {tool} config_home=/tmp/{tool}\n"),
            );
            let err = read_identity(Some(file.path()), None).unwrap_err();
            assert!(
                err.to_string().contains(&format!(
                    "config_home is not supported for {tool}: its account variable is unverified"
                )),
                "{err}"
            );
        }
    }

    #[test]
    fn a_client_cannot_relocate_to_its_tools_default_home() {
        for (tool, default) in [("claude", ".claude"), ("codex", ".codex")] {
            let rooted = NamedTemp::new(
                "client-default-home",
                &format!("[clients]\nx = {tool} config_home=$HOME/{default}\n"),
            );
            let err = read_identity(Some(rooted.path()), None).unwrap_err();
            assert!(
                err.to_string().contains("use the default client"),
                "{tool}: {err}"
            );

            let absolute = NamedTemp::new(
                "client-absolute-default-home",
                &format!(
                    "[clients]\nx = {tool} config_home=/home/person/{default}\n\
                     [profiles]\np = \"x\"\n"
                ),
            );
            let cfg =
                read_identity(Some(absolute.path()), None).expect("structurally valid config");
            let err = cfg
                .command("p", Some(Path::new("/home/person")))
                .unwrap_err();
            assert!(
                err.to_string().contains("use the default client"),
                "{tool}: {err}"
            );
        }
    }

    #[test]
    fn a_profile_cannot_assign_or_unset_its_clients_account_variable() {
        for command in [
            "CLAUDE_CONFIG_DIR=/other cc",
            "env -u CLAUDE_CONFIG_DIR cc",
            "env CLAUDE_CONFIG_DIR=/other cc",
        ] {
            let file = NamedTemp::new(
                "client-conflict",
                &format!("[clients]\ncc = claude config_home=/client\n[profiles]\np = {command}\n"),
            );
            let err = read_identity(Some(file.path()), None).unwrap_err();
            assert!(
                matches!(err, ConfigError::ClientEnvConflict { ref variable, .. } if variable == "CLAUDE_CONFIG_DIR"),
                "{command:?}: {err}"
            );
        }
    }

    #[test]
    fn a_same_file_duplicate_client_label_refuses_like_a_duplicate_profile() {
        let file = NamedTemp::new("dup-client", "[clients]\ncc = claude\ncc = codex\n");
        assert!(matches!(
            read_identity(Some(file.path()), None).unwrap_err(),
            ConfigError::DuplicateKey { section, key, line: 3, .. }
                if section == "clients" && key == "cc"
        ));
    }

    #[test]
    fn client_parse_and_command_resolution_are_deterministic_for_10000_inputs() {
        let mut state = 0x4d59_5df4_d0f3_3173_u64;
        for case in 0..10_000 {
            let len = usize::try_from(state % 96).unwrap_or_default() + 1;
            let mut bytes = Vec::with_capacity(len);
            for _ in 0..len {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                bytes.push(state.to_le_bytes()[0]);
            }
            let arbitrary = String::from_utf8_lossy(&bytes).into_owned();
            let path = Path::new("property");
            assert_eq!(
                parse_client(path, "cc", case + 1, &arbitrary),
                parse_client(path, "cc", case + 1, &arbitrary)
            );

            let cfg = IdentityConfig {
                clients: vec![(
                    "cc".to_owned(),
                    Client {
                        executable: "claude".to_owned(),
                        config_home: None,
                        manual_resets: None,
                        manual_resets_note: None,
                        tool: crate::tool::ToolKind::Claude,
                    },
                )],
                profiles: vec![
                    ("candidate".to_owned(), format!("cc {arbitrary}")),
                    ("variable".to_owned(), arbitrary.clone()),
                    ("raw".to_owned(), format!("/raw/tool {arbitrary}")),
                ],
                ..IdentityConfig::default()
            };
            assert_eq!(
                cfg.command("candidate", Some(Path::new("/home/a"))),
                cfg.command("candidate", Some(Path::new("/home/a")))
            );
            assert_eq!(
                cfg.command("variable", Some(Path::new("/home/a"))),
                cfg.command("variable", Some(Path::new("/home/a")))
            );
            let raw = cfg.profile("raw").unwrap_or_default();
            let resolved = cfg
                .command("raw", Some(Path::new("/home/a")))
                .expect("raw resolution cannot fail")
                .expect("raw profile exists");
            assert_eq!(resolved.as_str(), raw, "case {case}");
        }
    }

    #[test]
    fn an_absent_global_can_be_parsed_from_a_default_without_writing_it() {
        let root = NamedDir::new("identity-default");
        let missing = root.path().join("config");
        let cfg = read_identity_with_global_default(
            Some(&missing),
            None,
            "[profiles]\nfable = \"claude\"\n[roster]\nlead = fable\n[workspace]\nmain = lead\n",
        )
        .expect("the embedded default parses");
        assert_eq!(cfg.roster_profile("lead"), Some("fable"));
        assert_eq!(cfg.profile("fable"), Some("claude"));
        #[allow(
            clippy::disallowed_methods,
            reason = "the unit fixture proves its absent input stayed absent"
        )]
        let missing_stayed_absent = !missing.exists();
        assert!(
            missing_stayed_absent,
            "parsing the fallback has zero effects"
        );
    }

    // Behaviour pin: an invalid in-memory default names the selected global
    // file, not <config>, and propagates the same refusal as existing text.
    #[test]
    fn overlay_default_refusal_names_the_selected_global_file() {
        let root = NamedDir::new("overlay-default-refusal");
        let missing = root.path().join("config");
        let error = read_identity_with_global_default(
            Some(&missing),
            None,
            "[roster]\nno:colons =\n[agents]\n",
        )
        .unwrap_err();
        assert_eq!(
            error,
            ConfigError::RosterKey {
                file: missing.clone(),
                key: "no:colons".to_owned(),
                line: 2,
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "Error: {}:2: invalid agent name 'no:colons' in [roster]. Names must match ^[A-Za-z0-9][A-Za-z0-9_-]{{0,63}}$.",
                missing.display()
            )
        );
    }

    #[test]
    fn identity_refuses_a_same_file_duplicate_a_legacy_section_and_a_bad_roster_key() {
        let dup = NamedTemp::new("dup", "[profiles]\na = \"one\"\na = \"two\"\n");
        assert_eq!(
            read_identity(Some(dup.path()), None).unwrap_err(),
            ConfigError::DuplicateKey {
                file: dup.path().to_owned(),
                section: "profiles".to_owned(),
                key: "a".to_owned(),
                line: 3
            }
        );
        let dup = NamedTemp::new("dupw", "[workspace]\nmain = a\nlayout = x\nmain = b\n");
        assert!(matches!(
            read_identity(Some(dup.path()), None).unwrap_err(),
            ConfigError::DuplicateKey { section, key, line: 4, .. } if section == "workspace" && key == "main"
        ));
        // Keys outside the identity set never collide (the glue reads them).
        let ok = NamedTemp::new(
            "dupl",
            "[workspace]\nlayout = x\nlayout = y\n[prompt]\na = 1\na = 2\n",
        );
        assert!(read_identity(Some(ok.path()), None).is_ok());
        let legacy = NamedTemp::new("legacy", "[profiles]\na = \"x\"\n\n[agents]\nb = \"y\"\n");
        let err = read_identity(Some(legacy.path()), None).unwrap_err();
        assert_eq!(
            err,
            ConfigError::LegacyAgents {
                file: legacy.path().to_owned(),
                line: 4
            }
        );
        assert!(
            err.to_string().contains("[agents] is not a v2 section"),
            "{err}"
        );
        let bad = NamedTemp::new("badkey", "[roster]\n2nd = a\nno:colons = b\n");
        assert_eq!(
            read_identity(Some(bad.path()), None).unwrap_err(),
            ConfigError::RosterKey {
                file: bad.path().to_owned(),
                key: "no:colons".to_owned(),
                line: 3
            },
            "a digit-leading roster key is legal; a colon is not"
        );
        let missing = Path::new("/no/such/v2");
        assert_eq!(
            read_identity(Some(missing), None).unwrap_err(),
            ConfigError::Unreadable(missing.to_path_buf())
        );
        assert_eq!(
            read_identity(None, None).expect("absence is empty"),
            IdentityConfig::default()
        );
    }

    #[test]
    fn parse_identity_agrees_with_the_file_reader_and_names_its_source_config() {
        let text = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n";
        let file = NamedTemp::new("pure", text);
        assert_eq!(
            parse_identity(text).expect("valid v2 text"),
            read_identity(Some(file.path()), None).expect("the same text, in a file"),
            "the pure parser is the one behind read_identity, not a second grammar"
        );
        // This input has no file, so a diagnostic names the source `<config>`.
        assert_eq!(
            parse_identity("[profiles]\na = \"one\"\na = \"two\"\n").unwrap_err(),
            ConfigError::DuplicateKey {
                file: Path::new("<config>").to_owned(),
                section: "profiles".to_owned(),
                key: "a".to_owned(),
                line: 3
            }
        );
    }

    #[test]
    fn parse_identity_in_is_the_file_reader_over_text_the_caller_holds() {
        let text = "[clients]\ncc = claude config_home=/client\n[profiles]\np = cc\n";
        let file = NamedTemp::new("pure-in", text);
        assert_eq!(
            parse_identity_in(file.path(), text).expect("valid text"),
            read_identity(Some(file.path()), None).expect("the same text, in a file"),
        );
        // The caller's file is named, and a client/env conflict refuses as the
        // file reader refuses it.
        let conflict = "[clients]\ncc = claude config_home=/client\n[profiles]\n\
            p = CLAUDE_CONFIG_DIR=/other cc\n";
        let file = NamedTemp::new("pure-in-conflict", conflict);
        let err = parse_identity_in(file.path(), conflict).unwrap_err();
        assert!(
            matches!(err, ConfigError::ClientEnvConflict { ref variable, .. } if variable == "CLAUDE_CONFIG_DIR"),
            "{err}"
        );
        assert_eq!(
            err,
            read_identity(Some(file.path()), None).unwrap_err(),
            "the same refusal the file reader gives"
        );
        assert_eq!(
            parse_identity_in(
                Path::new("/g/config"),
                "[profiles]\na = \"one\"\na = \"two\"\n"
            )
            .unwrap_err(),
            ConfigError::DuplicateKey {
                file: Path::new("/g/config").to_owned(),
                section: "profiles".to_owned(),
                key: "a".to_owned(),
                line: 3
            }
        );
    }

    #[test]
    fn a_key_claimed_twice_refuses_even_when_one_claim_has_no_value() {
        // Colead round-2 IMPORTANT-1: the duplicate gate sees the raw claim.
        let cases = [
            ("profiles", "[profiles]\na =\na = \"x\"\n", "a"),
            ("profiles", "[profiles]\na = \"x\"\na =\n", "a"),
            ("roster", "[roster]\nlead =\nlead = cc\n", "lead"),
            ("roster", "[roster]\nlead = cc\nlead = # note\n", "lead"),
            ("workspace", "[workspace]\nmain =\nmain = lead\n", "main"),
            ("workspace", "[workspace]\nmain = lead\nmain =\n", "main"),
        ];
        for (section, text, key) in cases {
            let f = NamedTemp::new("dupclaim", text);
            assert_eq!(
                read_identity(Some(f.path()), None).unwrap_err(),
                ConfigError::DuplicateKey {
                    file: f.path().to_owned(),
                    section: section.to_owned(),
                    key: key.to_owned(),
                    line: 3
                },
                "{text:?}"
            );
        }
        // A comment is not a claim — control.
        let f = NamedTemp::new("dupcomment", "[roster]\n# lead = old\nlead = cc\n");
        assert!(read_identity(Some(f.path()), None).is_ok());
    }

    #[test]
    fn only_the_v1_agents_header_refuses_and_every_other_name_opens_its_section() {
        let file = Path::new("f");
        assert_eq!(
            identity_section(file, 7, "agents".to_owned()),
            Err(ConfigError::LegacyAgents {
                file: file.to_owned(),
                line: 7
            })
        );
        for name in ["profiles", "Agents", "agents_", "prompt"] {
            assert_eq!(
                identity_section(file, 7, name.to_owned()),
                Ok(name.to_owned())
            );
        }
    }

    #[test]
    fn a_key_is_claimed_once_per_section_and_the_repeat_names_its_line() {
        let file = Path::new("f");
        let mut seen = Vec::new();
        for (section, key) in [("profiles", "a"), ("roster", "a"), ("profiles", "b")] {
            assert_eq!(claim_once(file, &mut seen, section, key, 2), Ok(()));
        }
        assert_eq!(
            claim_once(file, &mut seen, "roster", "a", 9),
            Err(ConfigError::DuplicateKey {
                file: file.to_owned(),
                section: "roster".to_owned(),
                key: "a".to_owned(),
                line: 9
            })
        );
    }

    #[test]
    fn an_identity_key_claim_skips_outside_its_grammar_and_refuses_bad_labels() {
        let file = Path::new("f");
        let skips = [
            ("", "a = x"),
            ("prices", "no:colons = x"),
            ("Profiles", "a = x"),
            ("profiles", "a"),
            ("profiles", "# a = x"),
            ("profiles", "1a = x"),
            ("profiles", "= x"),
            ("workspace", "layout = x"),
            ("workspace", "mainly = x"),
            ("workspace", "no:colons = x"),
            ("roster", "# no:colons = x"),
        ];
        for (section, line) in skips {
            assert_eq!(
                identity_key_claim(file, section, 3, line),
                Ok(None),
                "[{section}] {line}"
            );
        }
        let claims = [
            ("profiles", "a =", "a"),
            ("profiles", "_a-b = x", "_a-b"),
            ("workspace", "main =", "main"),
            ("workspace", "workers = a, b", "workers"),
            ("roster", "2nd = p", "2nd"),
            ("roster", "env = p", "env"),
            ("clients", "cc = ./not-judged-here", "cc"),
        ];
        for (section, line, key) in claims {
            assert_eq!(
                identity_key_claim(file, section, 3, line),
                Ok(Some(key)),
                "[{section}] {line}"
            );
        }
        let refusals = [
            (
                "roster",
                "no:colons = p",
                ConfigError::RosterKey {
                    file: file.to_owned(),
                    key: "no:colons".to_owned(),
                    line: 3,
                },
            ),
            (
                "roster",
                "= p",
                ConfigError::RosterKey {
                    file: file.to_owned(),
                    key: String::new(),
                    line: 3,
                },
            ),
            (
                "clients",
                "_bad = x",
                ConfigError::ClientKey {
                    file: file.to_owned(),
                    key: "_bad".to_owned(),
                    line: 3,
                },
            ),
            (
                "clients",
                "env =",
                ConfigError::ClientEntry {
                    file: file.to_owned(),
                    client: "env".to_owned(),
                    line: 3,
                    reason: "offending word 'env': the label is reserved prefix syntax".to_owned(),
                },
            ),
        ];
        for (section, line, expected) in refusals {
            assert_eq!(
                identity_key_claim(file, section, 3, line),
                Err(expected),
                "[{section}] {line}"
            );
        }
    }

    #[test]
    fn quota_awareness_defaults_on_with_the_look_knob_grammar() {
        // Absent (empty) is ON — today's behaviour. Same opt-out grammar as
        // theme/icons/motion: only an explicit off-word disables.
        assert!(super::quota_aware(""));
        assert!(super::quota_aware("on"));
        assert!(super::quota_aware("ON"));
        assert!(super::quota_aware(" yes "));
        assert!(super::quota_aware("bogus"));
        for off in [
            "off", "OFF", " Off ", "false", "FALSE", "no", "0", "none", "ascii",
        ] {
            assert!(!super::quota_aware(off), "{off:?} must mean unaware");
        }
    }

    /// The `@ae_agents` client cell carries the operator's `[clients]` label —
    /// agent-shaped, capped at 32 cells so 64 of them cannot crowd a roster
    /// out of its 4 KiB on their own. The writer and the reader both ask this
    /// one predicate; the legacy short codes and `-` stay accepted beside it
    /// at the read site, never here.
    #[test]
    fn the_roster_client_label_is_agent_shaped_capped_at_32() {
        // `CC` is no legacy token (those are lowercase) but IS a label the
        // config parser accepts, so the cell takes it.
        for label in ["claude", "cc-work", "codex", "muse", "CC", "a", "0x"] {
            assert!(super::is_client_label(label), "{label:?} rides");
        }
        assert!(super::is_client_label(&"l".repeat(32)), "32 rides");
        let over = "l".repeat(33);
        let far = "l".repeat(200);
        for hostile in [
            "",
            "-",
            "cc work",
            "cc#x",
            "cc:x",
            "cc;x",
            "-l",
            "_l",
            "cc-work!",
            over.as_str(),
            far.as_str(),
        ] {
            assert!(!super::is_client_label(hostile), "{hostile:?} falls back");
        }
        assert!(!super::is_client_label("cc\0work"), "NUL falls back");
        assert!(!super::is_client_label("cc\x7fwork"), "DEL falls back");
    }

    /// The display-only label lookup behind the roster's client cell: which
    /// `[clients]` row a profile's launch word names, WITHOUT expanding it.
    /// An expansion failure (`$HOME` unavailable, a refused client home) must
    /// never cost the label — the seat is running that client either way.
    #[test]
    fn profile_client_label_names_the_clients_row_without_expanding() {
        let (_f, cfg) = v2(
            "[clients]\nclaude = claude\ncc-work = claude config_home=$HOME/.claude-work\n\
             codex = codex\n[profiles]\np1 = claude --model fable\np2 = cc-work --model fable\n\
             p3 = codex --full-auto\np4 = /usr/bin/Muse --model fable\n\
             p5 = nosuchclient --x\np6 = \"unclosed quote\n[roster]\nlead = p1\n\
             [workspace]\nmain = lead\n",
        );
        for (profile, label) in [
            ("p1", Some("claude")),
            ("p2", Some("cc-work")),
            ("p3", Some("codex")),
            ("p4", None),
            ("p5", None),
            ("p6", None),
            ("missing", None),
        ] {
            assert_eq!(
                cfg.profile_client_label(profile).as_deref(),
                label,
                "{profile}"
            );
        }
        // The label survives what the expansion cannot: no home, no loss.
        assert!(cfg.command("p2", None).is_err(), "expansion needs a home");
        assert_eq!(cfg.profile_client_label("p2").as_deref(), Some("cc-work"));
        // Where the expansion succeeds the two agree — one rule, not two.
        let home = Path::new("/Users/a");
        for profile in ["p1", "p2", "p3", "p4", "p5", "p6"] {
            let expanded = cfg
                .command(profile, Some(home))
                .expect("expands")
                .expect("exists");
            assert_eq!(
                cfg.profile_client_label(profile).as_deref(),
                expanded.client_label(),
                "{profile}"
            );
        }
    }

    #[test]
    fn quota_awareness_resolves_pin_over_config_over_on() {
        use super::resolve_quota_aware;
        // The off-diagonal: a pre-knob session (no pin) honours live config.
        assert!(!resolve_quota_aware(None, Some("off")));
        assert!(resolve_quota_aware(None, Some("on")));
        assert!(resolve_quota_aware(None, None), "no source at all stays ON");
        // The pin wins over config either way; an empty pin is no pin.
        assert!(!resolve_quota_aware(Some("off"), Some("on")));
        assert!(resolve_quota_aware(Some("on"), Some("off")));
        assert!(!resolve_quota_aware(Some(""), Some("off")));
        assert!(resolve_quota_aware(Some(""), None));
    }

    fn bad_name(seat: &str, name: &str) -> Violation {
        Violation::BadName {
            seat: seat.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn roster_name_violations_are_what_a_launch_finds_in_the_stated_names() {
        use super::roster_name_violations as found;
        // Outside the grammar, with the seat label a launch prints; main first, then the
        // workers in config order.
        assert_eq!(
            found(Some("cl:"), None),
            [bad_name("workspace.main", "cl:")]
        );
        assert_eq!(
            found(Some("cl"), Some("oc:, cl:x")),
            [
                bad_name("workspace.workers", "oc:"),
                bad_name("workspace.workers", "cl:x")
            ]
        );
        assert_eq!(
            found(Some("a b"), Some("ok,-x")),
            [
                bad_name("workspace.main", "a b"),
                bad_name("workspace.workers", "-x")
            ]
        );
        assert_eq!(
            found(Some("cl"), Some("a\u{1f}b")),
            [bad_name("workspace.workers", "a\u{1f}b")],
            "a name carrying the compact tuple separator is no name"
        );
        let longest = "x".repeat(64);
        assert!(found(Some(&longest), None).is_empty());
        assert_eq!(
            found(Some(&format!("{longest}x")), None).len(),
            1,
            "capped at 64"
        );
        // No main, or a blank one.
        for main in [None, Some(""), Some("  ")] {
            assert_eq!(found(main, None), [Violation::MainMissing], "{main:?}");
        }
        // An empty worker entry is a violation at its 1-based position; a list that is
        // empty or blank as a whole is no workers.
        assert_eq!(
            found(Some("lead"), Some("a,,b")),
            [Violation::EmptyWorker { position: 2 }]
        );
        assert_eq!(
            found(Some("lead"), Some("a,b,")),
            [Violation::EmptyWorker { position: 3 }]
        );
        assert!(found(Some("lead"), Some("")).is_empty());
        assert!(found(Some("lead"), Some("  ")).is_empty());
        // A name two seats hold.
        assert_eq!(
            found(Some("lead"), Some("a, lead")),
            [Violation::NameTwice {
                seat: "workspace.workers".to_owned(),
                name: "lead".to_owned()
            }]
        );
        assert!(found(Some("lead"), Some("a, b_2 ,C-3")).is_empty());
    }
    // ---- the seat prompt proof and its re-seed ------------------------------

    /// The seat template's prompt block, replaced by `body`.
    fn with_prompt(body: &str) -> String {
        format!("[prompt]\ninstructions = \"\"\"\n{body}\n\"\"\"\n")
    }

    /// The packet inserts both blocks together immediately before Boundaries.
    fn web_charter_blocks(text: &str) -> &str {
        let (_, tail) = text
            .split_once("## Topics, tags and decisions\n")
            .expect("the Topics block");
        tail.split_once("\n## Boundaries\n")
            .expect("the end of the Owner lines block")
            .0
    }

    fn web_charter_prompt() -> String {
        prompt_rows(include_str!(
            "../../contrib/aeorchestrator/orchestrator.config"
        ))
        .pop()
        .expect("the effective prompt")
        .value
    }

    #[test]
    fn web_charter_uses_the_same_topic_and_owner_rules_in_the_seat_and_the_handbook() {
        let prompt = web_charter_prompt();
        let blocks = web_charter_blocks(&prompt);
        assert_eq!(
            blocks,
            web_charter_blocks(include_str!("../../contrib/aeorchestrator/CHARTER.md"))
        );
        for fragment in [
            "topic-<slug>",
            "state: <word>",
            "`needs`",
            "`moving`",
            "`quiet`",
            "`parked`",
            "`closed`",
            "#reserved",
            "never open a topic record with the slug `reserved`",
            "## Owner lines from ae web",
            "`#<slug> keep`",
            "`#<slug> ask`",
            "`#<slug> close <reason>`",
            "`D<n> <answer>`",
            "`#<slug> new <title>`",
            "`#<slug>: <text>`",
            "`#<slug> D<n>: <text>`",
            "is ordinary conversation in that topic",
            "desk show",
            "--owner-input <ask-id>",
        ] {
            assert!(blocks.contains(fragment), "the charter lacks {fragment:?}");
        }
        let marker = "Begin every reply about one topic with that topic's `#<slug>`";
        assert!(blocks.lines().any(|line| line.contains(marker)));
        assert_eq!(charter_version(&prompt), 9);
    }

    /// Charter 7 teaches the orchestrator the two abilities of v2026.12.41: it
    /// keeps `progress:` and `running:` current in the record of a moving topic,
    /// and it moves a seat of another session that sits at a vendor usage limit
    /// with `ae reseat`. The seeded prompt and the handbook carry both, the
    /// topic sentences stand in the Topics block, the reseat bullet in the
    /// Boundaries block. That bullet needs the owner's authority, names the
    /// config row it reads the candidate from (the target instance's global
    /// config, not only the default one), tells the seat to hand off with the
    /// profile left to the owner when it has no candidate or cannot prove that
    /// config, to give the owner the command ae printed after a refusal,
    /// and the refusal list no longer claims that ae refuses every reseat of
    /// another seat.
    #[test]
    fn charter_teaches_topic_progress_and_the_limit_reseat_in_the_seat_and_the_handbook() {
        let prompt = web_charter_prompt();
        for (source, text) in [
            ("seeded prompt", prompt.as_str()),
            (
                "handbook",
                include_str!("../../contrib/aeorchestrator/CHARTER.md"),
            ),
        ] {
            let topics = web_charter_blocks(text);
            for required in [
                "`progress:`",
                "`running:`",
                "Keep `progress:` and `running:` current in the record of every `moving` topic",
                "never put progress into `last:`",
                "`progress:` is a whole number from 0 to 100",
            ] {
                assert!(
                    topics.contains(required),
                    "{source}: Topics lack {required:?}"
                );
            }
            let (_, boundaries) = text
                .split_once("\n## Boundaries\n")
                .expect("the Boundaries block");
            let bullet = boundaries
                .lines()
                .find(|line| line.contains("`ae reseat <session> <agent> --using <profile>`"))
                .unwrap_or_else(|| panic!("{source}: no limit-reseat bullet"));
            for required in [
                "owner standing rule",
                "input id",
                "`[auto_reseat]`",
                "global config of the target session's ae instance",
                "`~/.ae/config` by default",
                "`<root>/config` for a named instance",
                "`CONFIG_FILE` for a checkout",
                "read only",
                "cannot prove which config the target uses",
                "left for the owner to supply",
                "never guess a profile",
                "the exact command ae printed",
                "target session's journal",
            ] {
                assert!(
                    bullet.contains(required),
                    "{source}: the limit-reseat bullet lacks {required:?}"
                );
            }
            let words = boundaries.split_whitespace().collect::<Vec<_>>().join(" ");
            for required in [
                "every reseat of another seat that is not at a proven vendor limit",
                "six caller-journaled lifecycle forms",
            ] {
                assert!(
                    words.contains(required),
                    "{source}: Boundaries lack {required:?}"
                );
            }
            assert!(
                !words.contains("every reseat of another seat and"),
                "{source}: the refusal list must not refuse every reseat of another seat"
            );
        }
    }

    #[test]
    fn web_charter_decide_example_parses_as_a_tagged_reserved_item() {
        let prompt = web_charter_prompt();
        let line = web_charter_blocks(&prompt)
            .split('`')
            .find(|part| part.starts_with("D7 | "))
            .expect("the example board line in the Topic block");
        let input = format!("DECIDE\n{line}");
        let items = crate::desk::parse_input(input.as_bytes()).expect("the real DECIDE grammar");
        assert_eq!(items.len(), 1);
        let text = items[0].text.as_str();
        assert!(text.chars().count() <= 160 && !text.contains('|'), "{text}");
        assert_eq!(
            crate::topic::tags(text).first().copied(),
            Some("billing-rollout")
        );
        assert!(text.split_whitespace().any(|token| token == "#reserved"));
    }

    #[test]
    fn web_charter_bookkeeping_examples_parse_as_topic_records() {
        let prompt = web_charter_prompt();
        let forms: Vec<_> = web_charter_blocks(&prompt).split('`').collect();
        for review in ["review: keep", "review: ask"] {
            assert!(forms.contains(&review), "the charter lacks {review}");
            let record = crate::topic::parse_record(review);
            assert_eq!(
                (record.state, record.title, record.close),
                (None, None, None)
            );
        }
        let close = forms
            .iter()
            .find(|part| part.starts_with("state: closed | close:"))
            .expect("the close record form");
        let close = crate::topic::parse_record(&close.replace("<reason>", r"Done \| parked \\"));
        assert_eq!(close.state.as_deref(), Some("closed"));
        assert_eq!(close.close.as_deref(), Some(r"Done | parked \"));

        let new = forms
            .iter()
            .find(|part| part.starts_with("title: <title shortened to 24 characters>"))
            .expect("the new topic record form");
        let new = crate::topic::parse_record(
            &new.replace("<title shortened to 24 characters>", "Launch")
                .replace("<the full title>", r"Launch \| verify \\ archive"),
        );
        assert_eq!(new.title.as_deref(), Some("Launch"));
        assert_eq!(new.state.as_deref(), Some("moving"));
        assert_eq!(new.what.as_deref(), Some(r"Launch | verify \ archive"));
        assert_eq!(
            new.src.as_deref(),
            Some("owner, new topic from the web page")
        );
    }

    #[test]
    fn a_marker_outside_the_effective_prompt_row_does_not_make_a_seat_prompt_current() {
        let old = with_prompt("the old prompt");
        assert!(!seat_prompt_is_current(&old));
        assert!(seat_prompt_is_current(&with_prompt(SEAT_PROMPT_MARKER)));
        for (tag, text) in [
            ("comment", format!("{old}# {SEAT_PROMPT_MARKER}\n")),
            (
                "section",
                format!("{old}[workspace]\nmain = {SEAT_PROMPT_MARKER}\n"),
            ),
            (
                "spawn_instructions",
                format!("{old}spawn_instructions = \"\"\"\n{SEAT_PROMPT_MARKER}\n\"\"\"\n"),
            ),
            (
                "later row",
                format!("{}instructions = old\n", with_prompt(SEAT_PROMPT_MARKER)),
            ),
        ] {
            assert!(!seat_prompt_is_current(&text), "{tag}: {text:?}");
        }
        // An unterminated block or an opener on another key is no config a launch reads.
        assert!(!seat_prompt_is_current(
            "[prompt]\ninstructions = \"\"\"\nopen"
        ));
        assert!(!seat_prompt_is_current(&format!(
            "[workspace]\nmain = \"\"\"\n{SEAT_PROMPT_MARKER}\n\"\"\"\n"
        )));
    }

    #[test]
    fn crlf_and_indentation_are_valid_in_a_current_seat_prompt() {
        let crlf = with_prompt(SEAT_PROMPT_MARKER).replace('\n', "\r\n");
        assert!(seat_prompt_is_current(&crlf));
        assert!(seat_prompt_is_current(&format!(
            "  [prompt]\n    instructions = \"\"\"\n{SEAT_PROMPT_MARKER}\n\"\"\"\n"
        )));
        assert!(seat_prompt_is_current(&format!(
            "[prompt]\ninstructions = {SEAT_PROMPT_MARKER}\n"
        )));
    }

    /// The seat template the release before the bound owner words seeded: the
    /// very file the acceptance fixtures pin.
    const PREVIOUS: &str = include_str!("../../tests/fixtures/orchestrator/s1a-previous.config");

    #[test]
    fn the_backup_is_the_first_name_nothing_holds() {
        let dir = std::env::temp_dir().join(format!("ae-seatbackup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("orchestrator.config");
        let name = |suffix: &str| dir.join(format!("orchestrator.config.pre-v1.2{suffix}"));
        assert_eq!(seat_backup_path(&path, "1.2"), name(""));
        std::fs::write(name(""), "a backup").expect("file");
        assert_eq!(seat_backup_path(&path, "1.2"), name("-2"));
        std::fs::create_dir(name("-2")).expect("a directory holds a name");
        std::os::unix::fs::symlink(dir.join("nowhere"), name("-3")).expect("dangling link");
        assert_eq!(seat_backup_path(&path, "1.2"), name("-4"));
        // Every name taken: the last one comes back and the exclusive create refuses it.
        for n in 4..=SEAT_BACKUP_NAMES {
            std::fs::write(name(&format!("-{n}")), "").expect("file");
        }
        assert_eq!(
            seat_backup_path(&path, "1.2"),
            name(&format!("-{SEAT_BACKUP_NAMES}"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_repair_is_one_quoted_command_that_ends_the_line() {
        let path = Path::new("/h/it's/orchestrator.config");
        let backup = Path::new("/h/it's/orchestrator.config.pre-v1");
        let tail = " sh '/h/it'\\''s/orchestrator.config' '/h/it'\\''s/orchestrator.config.pre-v1'";
        let line = seat_config_repair(path, backup, None);
        assert!(line.ends_with(tail), "{line}");
        assert!(
            line.contains("{ ae stop orchestrator; ae orchestrator; }")
                && line.contains("[ -e \"$2\" ] || [ -L \"$2\" ]")
                && !line.contains('\n'),
            "{line}"
        );
        let named = seat_config_repair(path, backup, Some("blue"));
        assert!(named.ends_with(tail), "{named}");
        assert!(
            named.contains("instance blue") && !named.contains("ae stop orchestrator"),
            "{named}"
        );
    }

    #[test]
    fn the_seat_template_is_current_and_its_predecessor_is_not() {
        assert!(seat_prompt_is_current(SEAT_TEMPLATE));
        assert!(!seat_prompt_is_current(PREVIOUS));
    }

    #[test]
    fn the_prompt_stanza_is_what_an_owner_edit_changes_and_a_blank_line_does_not() {
        let (head, known) = PREVIOUS.split_once("[prompt]\n").expect("old prompt");
        let bare = seat_prompt_stanza(PREVIOUS).expect("the template stanza");
        assert_eq!(bare, known.trim_end());
        // A later section ends the stanza, and the blank space before it is no part of it.
        let later = format!("{PREVIOUS}\n[workspace]\nmain = mine\n# end\n");
        assert_eq!(seat_prompt_stanza(&later), Some(bare));
        assert_eq!(
            seat_prompt_stanza(&format!("# mine\n{PREVIOUS}")),
            Some(bare),
            "a line above the header is not in the stanza"
        );
        // Anything else in the prompt section, before the next header, is an
        // owner's edit of the stanza: after the block, and before it too.
        for (tag, text) in [
            ("comment before", format!("{head}[prompt]\n# note\n{known}")),
            (
                "earlier row",
                format!("{head}[prompt]\ninstructions = early\n{known}"),
            ),
            ("blank line before", format!("{head}[prompt]\n\n{known}")),
            ("comment after", format!("{PREVIOUS}# owner\n")),
            ("later winner", format!("{PREVIOUS}instructions = mine\n")),
            ("edited block", PREVIOUS.replace("router", "RouTer")),
            ("crlf copy", PREVIOUS.replace('\n', "\r\n")),
        ] {
            assert_ne!(seat_prompt_stanza(&text), Some(bare), "{tag}");
        }
        assert_eq!(seat_prompt_stanza(""), None);
        assert_eq!(seat_prompt_stanza("[workspace]\nmain = a\n"), None);
    }

    #[test]
    fn replacing_the_prompt_row_changes_that_row_and_no_other_byte() {
        let (head, known) = PREVIOUS.split_once("[prompt]\n").expect("old prompt");
        let (_, new) = SEAT_TEMPLATE.split_once("[prompt]\n").expect("new prompt");
        let prefixed = format!("# mine\n{head}[prompt]\n{known}");
        assert_eq!(
            seat_prompt_replaced(&prefixed),
            Some(format!("# mine\n{head}[prompt]\n{new}")),
            "the old prompt becomes the current one"
        );
        // A later section survives untouched, a blank line before it too.
        let later = format!("{prefixed}\n[workspace]\nmain = mine\n# end\n");
        assert_eq!(
            seat_prompt_replaced(&later),
            Some(format!(
                "# mine\n{head}[prompt]\n{new}\n[workspace]\nmain = mine\n# end\n"
            ))
        );
        assert_eq!(seat_prompt_replaced(""), None);
        assert_eq!(seat_prompt_replaced("[workspace]\nmain = a\n"), None);
    }

    #[test]
    fn a_header_the_launch_does_not_see_does_not_open_a_prompt_section() {
        // A non-breaking space before the second header: `trim()` strips it,
        // the launch's ASCII-space trim does not, so the row below belongs to
        // `[workspace]` and the old prompt stays the effective one.
        let marker = SEAT_PROMPT_MARKER;
        let hidden = format!(
            "[prompt]\ninstructions = old\n[workspace]\n\u{a0}[prompt]\ninstructions = {marker}\n"
        );
        assert!(!seat_prompt_is_current(&hidden));
        let shown = format!(
            "[prompt]\ninstructions = old\n[workspace]\n[prompt]\ninstructions = {marker}\n"
        );
        assert!(seat_prompt_is_current(&shown));
    }

    #[test]
    fn the_text_walk_reports_the_bytes_each_row_covers() {
        let text = concat!(
            "[workspace]\r\n",
            "main = a\r\n",
            "[prompt]\n",
            "instructions = \"\"\"\n",
            "one\n",
            "two\n",
            "\"\"\"\n",
            "instructions = tail\n",
            "dropped"
        );
        let entries = text_entries(Path::new("<config>"), text);
        let rows: Vec<(&str, &str, &str)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.key.as_str(),
                    entry.value.as_str(),
                    text.get(entry.span.clone()).expect("a span of the text"),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("workspace.main", "a", "main = a\r\n"),
                (
                    "prompt.instructions",
                    "one\ntwo",
                    "instructions = \"\"\"\none\ntwo\n\"\"\"\n"
                ),
                ("prompt.instructions", "tail", "instructions = tail\n"),
            ],
            "the final line with no newline is dropped, a block covers opener to closer"
        );
    }
}
