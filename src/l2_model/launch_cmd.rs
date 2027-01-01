//! The launch-command lexer: which binary a profile's command line runs.
//!
//! A profile's value is an OPERATOR-AUTHORED shell command line (env
//! assignments, quoted arguments, `$HOME` expansions are all in use). ae never
//! executes it outside a pane's own shell — see the identity plan's command
//! execution contract — but it must CLASSIFY it: the binary name becomes
//! `agent_bin.<slot>`, and the tool kind selects the harness channel the
//! rendered context rides on. The rules:
//!
//! - words are split on spaces and tabs, honouring single quotes (everything
//!   literal), double quotes (`\` escapes only `"`, `\`, `$`, `` ` `` and a
//!   newline), and bare backslashes;
//! - the prefix words `env`, `-i` (no argument), `-u <name>` (one argument) and
//!   `VAR=value` are skipped; the first other word is the binary;
//! - an unterminated quote or a trailing bare backslash is MALFORMED, and so is
//!   a line with nothing but prefix words: the answer is "no binary", never a
//!   guess. A wrong classification splices a mis-shaped command into a live
//!   pane; an unknown one costs a degraded launch. Fail toward unknown.
//!
//! Validation is scoped to what is consumed — the prefix and the binary word.
//! The tail is not lexed: `codex --yolo # note\` is a valid line (the backslash
//! sits in a comment) and ae makes no claim about it.

/// The command line split at its binary word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// Everything before the binary word — the env prefix, verbatim.
    pub prefix: String,
    /// The binary word as written (quotes and escapes included).
    pub binary_raw: String,
    /// The binary word with its quoting resolved.
    pub binary: String,
    /// Everything after the binary word, verbatim.
    pub rest: String,
}

impl Split {
    /// The bare binary name: path stripped.
    #[must_use]
    pub fn binary_name(&self) -> &str {
        self.binary.rsplit('/').next().unwrap_or(&self.binary)
    }
}

use std::path::{Path, PathBuf};

use crate::config::ResolvedCommand;
use crate::effort::Level;
use crate::json::Value;
use crate::tool::{EffortSpec, ToolKind};

/// The assignment-word predicate lives in [`crate::words`]; this path keeps it
/// for the callers that name it through the launch-command parser.
pub(crate) use crate::words::is_assignment;

/// Split `cmd` at its binary word, or `None` when it is malformed or carries
/// nothing but prefix words.
#[must_use]
pub fn split_binary(cmd: &str) -> Option<Split> {
    let chars: Vec<char> = cmd.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut skip = false;
    loop {
        while i < n && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i >= n {
            return None;
        }
        let wstart = i;
        let mut word = String::new();
        let mut quote: Option<char> = None;
        while i < n {
            let ch = chars[i];
            match quote {
                Some('\'') => {
                    if ch == '\'' {
                        quote = None;
                    } else {
                        word.push(ch);
                    }
                }
                Some(_) => {
                    // Double quotes.
                    if ch == '\\' {
                        let next = *chars.get(i + 1)?;
                        match next {
                            '"' | '\\' | '$' | '`' => {
                                word.push(next);
                                i += 1;
                            }
                            '\n' => i += 1,
                            _ => word.push(ch),
                        }
                    } else if ch == '"' {
                        quote = None;
                    } else {
                        word.push(ch);
                    }
                }
                None => {
                    if ch == '\\' {
                        i += 1;
                        word.push(*chars.get(i)?);
                    } else if ch == '\'' || ch == '"' {
                        quote = Some(ch);
                    } else if ch == ' ' || ch == '\t' {
                        break;
                    } else {
                        word.push(ch);
                    }
                }
            }
            i += 1;
        }
        // An unterminated quote is malformed too.
        if quote.is_some() {
            return None;
        }
        if skip {
            skip = false;
            continue;
        }
        match word.as_str() {
            "env" | "-i" => {}
            "-u" => skip = true,
            w if w.contains('=') => {}
            _ => {
                return Some(Split {
                    prefix: chars[..wstart].iter().collect(),
                    binary_raw: chars[wstart..i].iter().collect(),
                    binary: word,
                    rest: chars[i..].iter().collect(),
                });
            }
        }
    }
}

/// Why a launch command is not ONE SIMPLE COMMAND — refused at plan time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A quote that never closes.
    UnterminatedQuote,
    /// A bare `\` at the end of the line.
    TrailingBackslash,
    /// `;`, `&`, `|` or a newline outside quotes — a second command, or a
    /// background/pipeline operator.
    ControlOperator(String),
    /// `#` starting a word outside quotes — everything after it (the fixed
    /// suffix included) would be a comment.
    Comment,
    /// `<` or `>` outside quotes — a redirection or process substitution.
    Redirection(String),
    /// `` ` `` or `$(` outside single quotes — command substitution stays
    /// active inside double quotes, so only the single-quoted or escaped form
    /// is plain bytes.
    Substitution(String),
    /// `(`, `)`, or a `{`/`}` not introduced by `$` outside quotes —
    /// grouping or brace expansion, either of which detaches the suffix.
    Grouping(String),
    /// A `${…}` parameter form ae does not implement — refused HERE because
    /// `_run` cannot expand it either, and a form only the validator accepted
    /// was a seat that planned green and then exited 1 in its own pane (colead
    /// Z2 BLOCKER-3).
    Parameter,
    /// Assignments only, or nothing: there is no command word.
    NoCommand,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnterminatedQuote => write!(f, "an unterminated quote"),
            Self::TrailingBackslash => write!(f, "a trailing backslash"),
            Self::ControlOperator(op) => {
                write!(f, "the shell control operator '{op}' outside quotes")
            }
            Self::Comment => write!(f, "a comment ('#' starting a word)"),
            Self::Redirection(op) => write!(f, "the redirection '{op}' outside quotes"),
            Self::Substitution(op) => {
                write!(f, "command substitution ('{op}') outside quotes")
            }
            Self::Grouping(op) => write!(f, "grouping or brace expansion ('{op}') outside quotes"),
            Self::Parameter => write!(f, "a ${{…}} parameter form ae does not implement"),
            Self::NoCommand => write!(f, "no command word (assignments only, or empty)"),
        }
    }
}

/// One simple command: leading assignments, then one argv vector — with the
/// RAW spans preserved so the validated fact is transported, never reparsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    /// The leading `NAME=value` words, as written.
    pub assignments: Vec<String>,
    /// The command words, as written (quoting preserved) — `words[0]` is the
    /// first command-line word; the harness is [`SimpleCommand::binary`].
    pub words: Vec<String>,
    /// The RAW leading-assignment span, byte-exact from the source (internal
    /// whitespace kept), empty when there are no assignments.
    pub assign_span: String,
    /// The RAW command-vector span, byte-exact from the source.
    pub argv_span: String,
    /// The resolved binary the pane will actually run (quoting resolved, path
    /// stripped, a contextual `env` prefix peeled) — the harness word.
    pub binary: String,
    /// Quote-resolved argv words, parallel to [`Self::words`].
    word_values: Vec<String>,
    /// Byte range of each argv word in the original command, parallel to
    /// [`Self::words`].
    word_spans: Vec<(usize, usize)>,
    /// Index of the executable inside `words` / `word_values`.
    binary_index: usize,
    /// Byte range of the executable word in the original command.
    binary_span: (usize, usize),
}

impl SimpleCommand {
    /// Which harness this command launches.
    #[must_use]
    pub fn tool(&self) -> ToolKind {
        ToolKind::from_binary_name(&self.binary)
    }

    /// Whether the harness is the first command word: no `env` prefix runs it.
    #[must_use]
    pub(crate) const fn runs_first(&self) -> bool {
        self.binary_index == 0
    }

    /// The quote-resolved words after the harness word.
    #[must_use]
    pub(crate) fn operands(&self) -> &[String] {
        self.word_values
            .get(self.binary_index + 1..)
            .unwrap_or_default()
    }
}

/// `cmd` up to its first bare `--` operand: the words a harness reads as options. A command
/// the lexer refuses is returned whole.
#[must_use]
pub(crate) fn option_scope(cmd: &str) -> &str {
    let Ok(command) = lex_simple_command(cmd) else {
        return cmd;
    };
    let end = command
        .word_values
        .iter()
        .zip(&command.word_spans)
        .skip(command.binary_index + 1)
        .find(|(word, _)| *word == "--");
    end.map_or(cmd, |(_, (start, _))| cmd[..*start].trim_end())
}

/// The model flag spellings ae may READ for a tool. Empty means ae never
/// reads or touches this tool's model.
///
/// Only the harnesses whose model flag and resume flag order were MEASURED are
/// listed (2026-09-13, `.local/proposal-modeldrift.md` B2): codex honors `-m`
/// before its `resume` subcommand, claude honors `--model` before `--resume`.
/// That measurement proves ae can FIND and REWRITE the flag; it does not prove
/// the text scraped from a live pane is a LEGAL VALUE for it — whether an
/// observation may be replayed is the adapter's own capability
/// ([`crate::tool::ModelSpec`]). The grammar itself lives in the adapter rows
/// (`src/l2_model/tool.rs`).
fn model_flag_names(tool: ToolKind) -> &'static [&'static str] {
    tool.adapter().model.flags()
}

/// Why a command does not carry exactly one model flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelFlagError {
    /// This tool has no model flag ae rewrites.
    Unsupported,
    /// No model flag word at all.
    Absent,
    /// More than one: ae will not guess which one the harness honors.
    Ambiguous,
    /// The flag word is present but its value is missing or unusable.
    MissingValue,
}

impl ModelFlagError {
    const fn line(self) -> &'static str {
        match self {
            Self::Unsupported => "this tool has no model flag ae preserves",
            Self::Absent => "the profile command carries no model flag",
            Self::Ambiguous => "the profile command carries more than one model flag",
            Self::MissingValue => "the profile command's model flag has no usable value",
        }
    }
}

/// One model flag occurrence in a lexed command.
struct ModelFlag<'n> {
    /// The flag word's index in [`SimpleCommand::words`].
    index: usize,
    /// The flag's own spelling, as written.
    name: &'n str,
    /// The value's index for the split form (`--model value`), absent for the
    /// joined form or a missing value.
    value_index: Option<usize>,
    /// The quote-resolved value.
    value: String,
}

impl ModelFlagError {
    /// The stable word a journal record names this failure by.
    const fn word(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Absent => "no-model-flag",
            Self::Ambiguous => "ambiguous-model",
            Self::MissingValue => "model-missing-value",
        }
    }
}

/// Find the ONE model flag of `tool` in a lexed command.
fn sole_model_flag(
    command: &SimpleCommand,
    tool: ToolKind,
) -> Result<ModelFlag<'static>, ModelFlagError> {
    let names = model_flag_names(tool);
    if names.is_empty() {
        return Err(ModelFlagError::Unsupported);
    }
    sole_flag(command, names)
}

/// The value of the ONE `flags` word `cmd` carries, by the rule the model
/// flag uses: absent, written twice, missing its value, or a command the
/// lexer refuses is `None`. It reads the names it is given, never an
/// adapter's, so asking it changes no tool's model behaviour.
#[must_use]
pub fn sole_flag_value(cmd: &str, flags: &[&str]) -> Option<String> {
    let command = lex_simple_command(cmd).ok()?;
    sole_flag(&command, flags).ok().map(|flag| flag.value)
}

/// Find the ONE word among `names` in a lexed command.
fn sole_flag<'n>(
    command: &SimpleCommand,
    names: &[&'n str],
) -> Result<ModelFlag<'n>, ModelFlagError> {
    let mut found: Option<ModelFlag<'n>> = None;
    for (index, word) in command.word_values.iter().enumerate() {
        for name in names {
            let Some(read) = flag_value_at(command, index, word, name) else {
                continue;
            };
            if found.is_some() {
                return Err(ModelFlagError::Ambiguous);
            }
            let (value, value_index) = read?;
            found = Some(ModelFlag {
                index,
                name,
                value_index,
                value,
            });
        }
    }
    found.ok_or(ModelFlagError::Absent)
}

/// Whether `word`, at `index`, is an occurrence of the flag `name`, and if so
/// its value and, for the split form, the value's index. `None`: no occurrence.
fn flag_value_at(
    command: &SimpleCommand,
    index: usize,
    word: &str,
    name: &str,
) -> Option<Result<(String, Option<usize>), ModelFlagError>> {
    let joined = word
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='));
    if word != name && joined.is_none() {
        return None;
    }
    if let Some(value) = joined {
        return Some(Ok((value.to_owned(), None)));
    }
    // A split flag's value may not itself be a flag word.
    Some(match command.word_values.get(index + 1) {
        Some(next) if !next.is_empty() && !next.starts_with('-') => {
            Ok((next.clone(), Some(index + 1)))
        }
        _ => Err(ModelFlagError::MissingValue),
    })
}

/// Every occurrence of `tool`'s model flag by [`sole_flag`]'s rule, in the
/// order written, where the command lexes and every occurrence has a value;
/// otherwise `None`. A description of what a refused command lists, never a
/// reading anything launches, drifts or resumes from.
pub(crate) fn model_flag_candidates(cmd: &str, tool: ToolKind) -> Option<Vec<String>> {
    let command = lex_simple_command(cmd).ok()?;
    let names = model_flag_names(tool);
    let mut values = Vec::new();
    for (index, word) in command.word_values.iter().enumerate() {
        for name in names {
            if let Some(read) = flag_value_at(&command, index, word, name) {
                values.push(read.ok()?.0);
            }
        }
    }
    Some(values)
}

/// A command without its `flag value` pairs for `flags`, and those pairs as
/// written, in order: the words a harness honors only behind its subcommand.
///
/// A pair is the flag word plus the word after it, or one `--flag=value` word;
/// only words after the binary count, up to a `--`. A flag with no word after
/// it stays put, and so does a command the lexer refuses (a shape the launch
/// validators already turn away). No `flags` returns `cmd` untouched.
pub(crate) fn split_flag_pairs(cmd: &str, flags: &[&str]) -> (String, String) {
    let lexed = (!flags.is_empty()).then(|| lex_simple_command(cmd).ok());
    let Some(Some(command)) = lexed else {
        return (cmd.to_owned(), String::new());
    };
    let (mut kept, mut moved) = (Vec::new(), Vec::new());
    let mut operands = false;
    let mut words = command.words.iter().zip(&command.word_values).enumerate();
    while let Some((index, (raw, value))) = words.next() {
        operands |= index > command.binary_index && value == "--";
        let joined = flags.iter().any(|flag| {
            value
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
        });
        if index <= command.binary_index || operands {
            kept.push(raw.as_str());
        } else if joined {
            moved.push(raw.as_str());
        } else if flags.contains(&value.as_str())
            && let Some((_, (next, _))) = words.next()
        {
            moved.extend([raw.as_str(), next.as_str()]);
        } else {
            kept.push(raw.as_str());
        }
    }
    let head = [command.assign_span.as_str()]
        .into_iter()
        .chain(kept)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (head, moved.join(" "))
}

/// The model a profile command pins, when it pins exactly one.
#[must_use]
pub(crate) fn model_flag_value(cmd: &str, tool: ToolKind) -> Option<String> {
    let command = lex_simple_command(cmd).ok()?;
    sole_model_flag(&command, tool).ok().map(|flag| flag.value)
}

/// The ONE model a profile command pins, by [`model_flag_value`]'s rule, keeping
/// apart what that reader folds into `None`: `Ok(None)` proves the command carries
/// no model flag, `Err` names why it proves neither that nor a value.
pub(crate) fn model_flag_read(cmd: &str, tool: ToolKind) -> Result<Option<String>, &'static str> {
    let command =
        lex_simple_command(cmd).map_err(|_| EffortRefusal::NotSimple(String::new()).word())?;
    match sole_model_flag(&command, tool) {
        Ok(flag) => Ok(Some(flag.value)),
        Err(ModelFlagError::Absent) => Ok(None),
        Err(error) => Err(error.word()),
    }
}

/// The model flag value and effort level a resolved profile pins on this
/// machine, each where its command proves exactly one.
///
/// Reads the selected config files exactly as `_run` reads them, then the
/// profile's command. A missing profile, an unreadable config or an unlexable
/// command pins nothing, never a guess.
#[must_use]
pub(crate) fn profile_pins(
    global: Option<&Path>,
    local: Option<&Path>,
    profile: &str,
    tool: ToolKind,
) -> crate::model_drift::Pins {
    let home = crate::doors::home();
    let command = if profile.contains(':') {
        global
            .and_then(|path| crate::compose::resolve(profile, path, home.as_deref()).ok())
            .filter(|request| request.word() == profile && request.tool() == tool)
            .map(|request| request.interactive().clone())
    } else {
        crate::config::read_identity(global, local)
            .ok()
            .and_then(|cfg| cfg.command(profile, home.as_deref()).ok()?)
    };
    command.map_or_else(crate::model_drift::Pins::default, |command| {
        // The seat's RECORDED tool reads the flags, not the command's binary.
        let read = crate::profile::adapter(command.as_str(), tool);
        crate::model_drift::Pins {
            model: read.model.known().cloned(),
            effort: read
                .effort
                .known()
                .map(String::as_str)
                .and_then(Level::parse),
        }
    })
}

/// Why a seat's observed model cannot be FOLLOWED into a configured pin value.
///
/// Every arm keeps today's behaviour byte-identical — the seat resumes on its
/// own pin — and every arm is SAID on the resume notice, because a silent
/// refusal reads as preservation. That notice is the only surface until the
/// deferred `modelfollow-list` slice adds the pre-restart `ae list` cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowRefusal {
    /// This tool has no model flag ae reads.
    Unsupported,
    /// The label is empty, over-long, or carries a control byte.
    Unusable,
    /// The seat's command pins no single usable flag, and ae never APPENDS one.
    Pinless,
    /// No configured profile pins a model this label satisfies.
    NoCandidate,
    /// Several distinct pin values do, and none is the more specific.
    Ambiguous(Vec<String>),
    /// The label already satisfies the seat's own pin.
    AlreadyPinned,
    /// The value is not a bare harness id, so no adapter's model flag takes it.
    NotAFlagValue,
    /// The identity config could not be read on this machine.
    Unreadable,
}

impl FollowRefusal {
    /// The ONE clause a refusal is said with, so the resume notice and the
    /// `ae list` cell the deferred slice adds cannot drift apart.
    #[must_use]
    pub fn why(&self, observed: &str) -> String {
        match self {
            Self::Unsupported => "this tool has no model flag ae follows".to_owned(),
            Self::Unusable => "the observed model is not a usable value".to_owned(),
            Self::Pinless => "the profile command carries no model flag to replace".to_owned(),
            Self::NoCandidate => format!("no profile for {observed}"),
            Self::Ambiguous(values) => format!("ambiguous ({})", values.join(", ")),
            Self::AlreadyPinned => format!("{observed} already satisfies the pin"),
            Self::NotAFlagValue => {
                format!("{observed} is a display label, not a value a model flag takes")
            }
            Self::Unreadable => "the identity config could not be read".to_owned(),
        }
    }
}

/// The longest observed label ae will carry into a lookup — the shape
/// `usage::is_model_id` already bounds a model name by.
const FOLLOW_LABEL_MAX: usize = 256;

/// What a [`family_skeleton`] keeps of the account a command runs against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Account {
    /// Every assignment stays, and the model flag is required: the follow's
    /// skeleton, which must never cross a login.
    Keep,
    /// The tool's own config-home assignment is dropped, so two logins of one
    /// setup compare equal, and a command with no model flag pins nothing.
    Drop,
}

/// One command reduced to everything BUT its model flag's VALUE, plus that value.
///
/// Under [`Account::Keep`] the leading assignments are PART of the skeleton,
/// because they carry the ACCOUNT the tool runs against: a `CLAUDE_CONFIG_DIR=`
/// prefix is the difference between two logins, and a candidate that changed it
/// would move the seat's conversation and its quota window. Both flag forms
/// reduce to the flag NAME. Every other word stays, in its order, so an argv
/// that differs in anything else — an effort, a permission, an executable
/// spelled another way, a reordering — is another skeleton.
pub(crate) fn family_skeleton(
    cmd: &str,
    tool: ToolKind,
    account: Account,
) -> Option<(Vec<String>, Option<String>)> {
    family_parts(cmd, tool, account, None)
}

/// The orchestrator's fallback compares the same words as a model follow,
/// allowing another login and an effort flag on just one side.
pub(crate) fn sibling_skeleton(cmd: &str, tool: ToolKind) -> Option<Vec<String>> {
    let effort = match effort_in(cmd, tool) {
        Ok((_, flag, _)) => Some(flag),
        Err(EffortRefusal::Absent | EffortRefusal::Unsupported) => None,
        Err(_) => return None,
    };
    let (words, pin) = family_parts(cmd, tool, Account::Drop, effort.as_ref())?;
    pin.map(|_| words)
}

fn family_parts(
    cmd: &str,
    tool: ToolKind,
    account: Account,
    effort: Option<&EffortFlag>,
) -> Option<(Vec<String>, Option<String>)> {
    let command = lex_simple_command(cmd).ok()?;
    let flag = match sole_model_flag(&command, tool) {
        Ok(flag) if flag.value.is_empty() => return None,
        Ok(flag) => Some(flag),
        Err(ModelFlagError::Absent | ModelFlagError::Unsupported) if account == Account::Drop => {
            None
        }
        Err(_) => return None,
    };
    let dropped = tool
        .adapter()
        .config_home_env
        .filter(|_| account == Account::Drop);
    let mut parts: Vec<String> = command
        .assignments
        .iter()
        .filter(|word| {
            dropped.is_none_or(|name| word.split_once('=').map(|(key, _)| key) != Some(name))
        })
        .cloned()
        .collect();
    for (index, value) in command.word_values.iter().enumerate() {
        if effort.is_some_and(|level| index == level.flag || index == level.value) {
            continue;
        }
        match &flag {
            Some(flag) if flag.value_index == Some(index) => {}
            Some(flag) if flag.index == index => parts.push(flag.name.to_owned()),
            _ => parts.push(value.clone()),
        }
    }
    Some((parts, flag.map(|flag| flag.value)))
}

/// [`family_skeleton`] under [`Account::Keep`]: the pin is required.
fn model_skeleton(cmd: &str, tool: ToolKind) -> Option<(Vec<String>, String)> {
    let (parts, pin) = family_skeleton(cmd, tool, Account::Keep)?;
    Some((parts, pin?))
}

/// The configured pin value a seat's OBSERVED model follows — PURE, over the
/// parsed config, so every live case is a unit case.
///
/// The operator's own `[profiles]` block IS the display-label-to-flag-value
/// table: ae never invents a spelling, it finds one the operator already wrote.
/// A candidate must differ from the SEAT's own command in the model flag's
/// value and its effort level ALONE, which preserves the account and every
/// other word by construction — the effort the seat resumes on is its own
/// record's, never a candidate's — and its pin must satisfy the label under this tool's own
/// [`crate::tool::PinMatch`]. The tie-break is over distinct pin VALUES and
/// never over profile labels, so an alias pair carrying one value is not a
/// disagreement; two values are answered only when exactly one names a version.
pub(crate) fn followed_pin_in(
    cfg: &crate::config::IdentityConfig,
    home: Option<&Path>,
    tool: ToolKind,
    seat_command: &str,
    observed: &str,
) -> Result<String, FollowRefusal> {
    if model_flag_names(tool).is_empty() {
        return Err(FollowRefusal::Unsupported);
    }
    if observed.is_empty()
        || observed.len() > FOLLOW_LABEL_MAX
        || observed.chars().any(char::is_control)
    {
        return Err(FollowRefusal::Unusable);
    }
    let pin_match = tool.adapter().pin_match;
    let (seat_skeleton, seat_pin) =
        model_skeleton(seat_command, tool).ok_or(FollowRefusal::Pinless)?;
    if crate::model_drift::satisfies(&seat_pin, observed, pin_match) {
        return Err(FollowRefusal::AlreadyPinned);
    }
    let mut values: Vec<String> = Vec::new();
    let seat_level = effort_flag(seat_command, tool).ok();
    for (profile, _) in &cfg.profiles {
        let Ok(Some(command)) = cfg.command(profile, home) else {
            continue;
        };
        let command = match seat_level {
            Some(level) => match replace_effort_flag(command.as_str(), tool, level) {
                Ok(text) => text,
                Err(_) => continue,
            },
            None => command.as_str().to_owned(),
        };
        let Some((skeleton, pin)) = model_skeleton(&command, tool) else {
            continue;
        };
        if skeleton != seat_skeleton || !crate::model_drift::satisfies(&pin, observed, pin_match) {
            continue;
        }
        if !values.contains(&pin) {
            values.push(pin);
        }
    }
    if values.len() == 1 {
        return values.pop().ok_or(FollowRefusal::NoCandidate);
    }
    if values.is_empty() {
        return Err(FollowRefusal::NoCandidate);
    }
    let mut versioned: Vec<String> = values
        .iter()
        .filter(|value| crate::model_drift::pin_names_a_version(value))
        .cloned()
        .collect();
    if versioned.len() == 1 {
        return versioned.pop().ok_or(FollowRefusal::NoCandidate);
    }
    values.sort();
    Err(FollowRefusal::Ambiguous(values))
}

/// [`followed_pin_in`] for a caller holding PATHS and the seat's already
/// resolved command, reading the identity config through the one owner exactly
/// as [`profile_pins`] does.
pub(crate) fn followed_pin(
    global: Option<&Path>,
    local: Option<&Path>,
    tool: ToolKind,
    seat_command: &str,
    observed: &str,
) -> Result<String, FollowRefusal> {
    if model_flag_names(tool).is_empty() {
        return Err(FollowRefusal::Unsupported);
    }
    let cfg = crate::config::read_identity(global, local).map_err(|_| FollowRefusal::Unreadable)?;
    let home = crate::doors::home();
    followed_pin_in(&cfg, home.as_deref(), tool, seat_command, observed)
}

/// Rewrite the SINGLE model flag's value in a profile command.
///
/// The flag must already exist: ae never appends one, because the launch argv
/// is the compatibility contract and an appended flag is a shape no measured
/// resume exercised. Every other word is kept as written.
///
/// # Errors
///
/// The refusal line when the command is not one simple command, carries no
/// model flag, carries more than one, or the value is unusable.
pub(crate) fn replace_model_flag(cmd: &str, tool: ToolKind, model: &str) -> Result<String, String> {
    if model.is_empty() || model.chars().any(char::is_control) {
        return Err("the observed model is not a usable value".to_owned());
    }
    let command = lex_simple_command(cmd)
        .map_err(|why| format!("the profile command is not one simple command — {why}"))?;
    let flag = sole_model_flag(&command, tool).map_err(|why| why.line().to_owned())?;
    let value = quote_model(model);
    let mut parts: Vec<String> = Vec::with_capacity(command.words.len() + 1);
    if !command.assign_span.is_empty() {
        parts.push(command.assign_span);
    }
    for (index, raw) in command.words.iter().enumerate() {
        if index == flag.value_index.unwrap_or(usize::MAX) {
            continue;
        }
        if index == flag.index {
            parts.push(format!("{} {value}", flag.name));
            continue;
        }
        parts.push(raw.clone());
    }
    Ok(parts.join(" "))
}

/// Quote a model value for one argv word: bare when it cannot need quoting.
/// Whether a value is a bare harness id — one argv word needing no quoting.
///
/// Every adapter whose frame draws the flag's own vocabulary draws a single
/// token (`gpt-6-astra`, `grok-4.6`, `muse-spark-1.3`). A DISPLAY label does not
/// (`Opus 5 (1M context)`), so this is what keeps one adapter's label out of
/// another adapter's argv when a profile is edited from one tool to the other
/// and happens to keep the same pin: the observation carries no tool provenance,
/// and this refuses in the only direction that is safe.
pub(crate) fn is_bare_flag_value(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_.+/[]:@".contains(ch))
}

fn quote_model(value: &str) -> String {
    if is_bare_flag_value(value) {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Why a profile command proves no single reasoning-effort level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffortRefusal {
    /// This harness has no effort setting ae reads, or the command launches
    /// another harness.
    Unsupported,
    /// The command is not one simple command.
    NotSimple(String),
    /// No effort setting at all.
    Absent,
    /// More than one, or a word ae cannot tell from one.
    Ambiguous,
    /// The setting is present but its value is missing.
    MissingValue,
    /// The value is no level this harness takes (clipped, control-free).
    UnknownLevel(String),
    /// The prefix sets or unsets the variable that overrides the flag.
    Environment,
}

impl EffortRefusal {
    /// The stable word a journal record names this refusal by.
    #[must_use]
    pub const fn word(&self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::NotSimple(_) => "not-simple",
            Self::Absent => "no-effort-flag",
            Self::Ambiguous => "ambiguous-effort",
            Self::MissingValue => "effort-missing-value",
            Self::UnknownLevel(_) => "unknown-effort",
            Self::Environment => "env-effort",
        }
    }
}

/// The one effort occurrence in a lexed command.
struct EffortFlag {
    /// The flag word's index in [`SimpleCommand::words`].
    flag: usize,
    /// The index of the word that carries the level: the flag word itself
    /// when joined.
    value: usize,
    /// What that word spells before the level.
    head: String,
    /// The whole occurrence reduced to one skeleton word.
    name: String,
    /// The level, still unchecked.
    level: String,
}

/// Find the ONE effort occurrence after the binary and before a `--`, past
/// which every word is an operand. A word that mentions the setting but is no
/// occurrence ae can read refuses as ambiguous.
fn sole_effort(
    command: &SimpleCommand,
    names: &[&str],
    key: Option<&str>,
) -> Result<EffortFlag, EffortRefusal> {
    effort_occurrences(command, names, key, true)?
        .pop()
        .ok_or(EffortRefusal::Absent)
}

/// The effort occurrences [`sole_effort`] reads, in the order written. `sole`
/// refuses a second one as ambiguous where it is met; otherwise every one is
/// listed and only an unreadable word or a missing value refuses.
fn effort_occurrences(
    command: &SimpleCommand,
    names: &[&str],
    key: Option<&str>,
    sole: bool,
) -> Result<Vec<EffortFlag>, EffortRefusal> {
    let mut index = command.binary_index + 1;
    let operands = command.word_values[index..]
        .iter()
        .position(|word| word == "--");
    let values =
        &command.word_values[..operands.map_or(command.word_values.len(), |at| index + at)];
    let mut found: Vec<EffortFlag> = Vec::new();
    while let Some(word) = values.get(index) {
        let joined = names
            .iter()
            .filter(|name| name.starts_with("--"))
            .find_map(|name| Some((*name, word.strip_prefix(name)?.strip_prefix('=')?)));
        let (name, carrier, value, head, width) = match names.iter().find(|name| *name == word) {
            Some(name) => {
                let next = values.get(index + 1).map_or("", String::as_str);
                (*name, next, index + 1, String::new(), 2)
            }
            None => match joined {
                Some((name, rest)) => (name, rest, index, format!("{name}="), 1),
                None if key.map_or_else(
                    || names.iter().any(|name| word.starts_with(name)),
                    |key| word.contains(key),
                ) =>
                {
                    return Err(EffortRefusal::Ambiguous);
                }
                None => {
                    index += 1;
                    continue;
                }
            },
        };
        let (head, level) = match key {
            None => (head, carrier),
            Some(key) => match carrier
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix('='))
            {
                Some(level) => (format!("{head}{key}="), level),
                None if carrier.contains(key) => return Err(EffortRefusal::Ambiguous),
                None => {
                    index += width;
                    continue;
                }
            },
        };
        if sole && !found.is_empty() {
            return Err(EffortRefusal::Ambiguous);
        }
        if level.is_empty() || (key.is_none() && width == 2 && level.starts_with('-')) {
            return Err(EffortRefusal::MissingValue);
        }
        found.push(EffortFlag {
            flag: index,
            value,
            head,
            name: key.map_or_else(|| name.to_owned(), |key| format!("{name} {key}")),
            level: level.to_owned(),
        });
        index += width;
    }
    Ok(found)
}

/// The adapter's effort grammar for one harness.
struct EffortGrammar {
    /// The flag spellings, or the config override's flag spellings.
    names: &'static [&'static str],
    /// The config key of a config override.
    key: Option<&'static str>,
    /// The levels the harness takes.
    vocabulary: &'static [Level],
    /// The variable that overrides the flag.
    env: Option<&'static str>,
}

/// `tool`'s effort grammar, or `Unsupported` where ae reads none.
fn effort_grammar(tool: ToolKind) -> Result<EffortGrammar, EffortRefusal> {
    match tool.adapter().effort {
        EffortSpec::Unsupported => Err(EffortRefusal::Unsupported),
        EffortSpec::Flag {
            names,
            vocabulary,
            env,
        } => Ok(EffortGrammar {
            names,
            key: None,
            vocabulary,
            env,
        }),
        EffortSpec::ConfigPair {
            flags,
            key,
            vocabulary,
        } => Ok(EffortGrammar {
            names: flags,
            key: Some(key),
            vocabulary,
            env: None,
        }),
    }
}

/// Every effort level a command writes for `tool`, as written and in order,
/// where [`effort_flag`] would refuse it only for naming more than one: the
/// candidates of an ambiguous setting. `None` when the command does not lex,
/// runs another harness, sets the overriding variable, or carries a word or
/// a missing value ae cannot read. Descriptive only: nothing launches,
/// drifts or resumes from it.
pub(crate) fn effort_candidates(cmd: &str, tool: ToolKind) -> Option<Vec<String>> {
    let grammar = effort_grammar(tool).ok()?;
    let command = lex_simple_command(cmd).ok()?;
    if command.tool() != tool
        || grammar
            .env
            .is_some_and(|variable| prefix_mentions(&command, variable))
    {
        return None;
    }
    let found = effort_occurrences(&command, grammar.names, grammar.key, false).ok()?;
    Some(found.into_iter().map(|flag| flag.level).collect())
}

/// A lexed command, its one effort occurrence and that occurrence's level.
fn effort_in(
    cmd: &str,
    tool: ToolKind,
) -> Result<(SimpleCommand, EffortFlag, Level), EffortRefusal> {
    let grammar = effort_grammar(tool)?;
    let command =
        lex_simple_command(cmd).map_err(|why| EffortRefusal::NotSimple(why.to_string()))?;
    if command.tool() != tool {
        return Err(EffortRefusal::Unsupported);
    }
    if grammar
        .env
        .is_some_and(|variable| prefix_mentions(&command, variable))
    {
        return Err(EffortRefusal::Environment);
    }
    let flag = sole_effort(&command, grammar.names, grammar.key)?;
    let level = Level::parse(&flag.level)
        .filter(|level| grammar.vocabulary.contains(level))
        .ok_or_else(|| {
            EffortRefusal::UnknownLevel(
                flag.level
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(32)
                    .collect(),
            )
        })?;
    Ok((command, flag, level))
}

/// The ONE reasoning-effort level a profile command sets.
///
/// # Errors
///
/// The [`EffortRefusal`] when the command proves no single level.
pub fn effort_flag(cmd: &str, tool: ToolKind) -> Result<Level, EffortRefusal> {
    effort_in(cmd, tool).map(|(_, _, level)| level)
}

/// Rewrite the ONE effort value in a profile command to `level`.
///
/// The occurrence keeps its form (split or joined, its flag spelling) and
/// every other byte of the command is kept as written. ae never appends one.
///
/// # Errors
///
/// The [`EffortRefusal`] when the command proves no single level, or
/// `UnknownLevel` when this harness does not take `level`.
pub fn replace_effort_flag(
    cmd: &str,
    tool: ToolKind,
    level: Level,
) -> Result<String, EffortRefusal> {
    let (command, flag, _) = effort_in(cmd, tool)?;
    let vocabulary = match tool.adapter().effort {
        EffortSpec::Flag { vocabulary, .. } | EffortSpec::ConfigPair { vocabulary, .. } => {
            vocabulary
        }
        EffortSpec::Unsupported => &[],
    };
    if !vocabulary.contains(&level) {
        return Err(EffortRefusal::UnknownLevel(level.word().to_owned()));
    }
    let (start, end) = command.word_spans[flag.value];
    Ok(format!(
        "{}{}{}{}",
        &cmd[..start],
        flag.head,
        level.word(),
        &cmd[end..]
    ))
}

/// One command reduced to everything BUT its effort value, plus that level:
/// the leading assignments as written, then every word quote-resolved, the
/// occurrence collapsed into one word that is the same for its split and
/// joined forms.
///
/// # Errors
///
/// The [`EffortRefusal`] when the command proves no single level.
pub fn effort_skeleton(cmd: &str, tool: ToolKind) -> Result<(Vec<String>, Level), EffortRefusal> {
    let (command, flag, level) = effort_in(cmd, tool)?;
    let mut parts = command.assignments.clone();
    for (index, value) in command.word_values.iter().enumerate() {
        if index == flag.flag {
            parts.push(flag.name.clone());
        } else if index != flag.value {
            parts.push(value.clone());
        }
    }
    Ok((parts, level))
}

/// One command reduced to what an exact resume of the SAME conversation may not
/// change, under the tool's measured [`crate::tool::KeepSpec`]: every word with
/// the ONE model flag's value dropped and, where effort may differ, the ONE
/// effort setting taken out whole, so an absent one equals any level. `None`
/// (unmeasured, unlexable, no single valued model flag, unreadable effort)
/// proves nothing.
pub(crate) fn keep_skeleton(cmd: &str, tool: ToolKind) -> Option<Vec<String>> {
    let crate::tool::KeepSpec::Measured {
        model_flags,
        effort,
    } = tool.adapter().resume.keep
    else {
        return None;
    };
    let command = lex_simple_command(cmd).ok()?;
    let model = sole_flag(&command, model_flags)
        .ok()
        .filter(|flag| !flag.value.is_empty())?;
    let level = if effort {
        match effort_in(cmd, tool) {
            Ok((_, flag, _)) => Some(flag),
            Err(EffortRefusal::Absent) => None,
            Err(_) => return None,
        }
    } else {
        None
    };
    let mut parts = command.assignments.clone();
    for (index, value) in command.word_values.iter().enumerate() {
        if model.value_index == Some(index)
            || level
                .as_ref()
                .is_some_and(|flag| index == flag.flag || index == flag.value)
        {
            continue;
        }
        parts.push(if index == model.index {
            model.name.to_owned()
        } else {
            value.clone()
        });
    }
    Some(parts)
}

/// Whether `from` and `to` are the same launch under [`keep_skeleton`]: an exact
/// resume of one could continue the other's conversation. THE ONE comparison
/// `reseat` decides a kept move by and auto reseat's ladder predicts one by.
pub(crate) fn keep_commands(from: &str, to: &str, tool: ToolKind) -> bool {
    keep_skeleton(from, tool).is_some_and(|from| keep_skeleton(to, tool) == Some(from))
}

/// The executable word selected by the same prefix grammar the executor uses.
pub(crate) struct LaunchBinary<'a> {
    /// Index inside [`SimpleCommand::words`].
    pub(crate) index: usize,
    /// Full quote-resolved word; paths are not stripped.
    pub(crate) word: &'a str,
    /// Byte range in the original command.
    pub(crate) span: (usize, usize),
}

/// Locate the executable after leading assignments and one contextual `env`
/// prefix. This is the shared classifier/rewriter rule.
#[must_use]
pub(crate) fn launch_binary(command: &SimpleCommand) -> LaunchBinary<'_> {
    LaunchBinary {
        index: command.binary_index,
        word: &command.word_values[command.binary_index],
        span: command.binary_span,
    }
}

/// Whether the executable prefix assigns or `env -u` unsets `variable`.
#[must_use]
pub(crate) fn prefix_mentions(command: &SimpleCommand, variable: &str) -> bool {
    if command.assignments.iter().any(|assignment| {
        assignment
            .split_once('=')
            .is_some_and(|(name, _)| name == variable)
    }) {
        return true;
    }
    let binary = launch_binary(command);
    if command.word_values.first().is_none_or(|word| word != "env") {
        return false;
    }
    let prefix = &command.word_values[1..binary.index];
    let mut index = 0;
    while index < prefix.len() {
        if prefix[index] == "-u" {
            if prefix.get(index + 1).is_some_and(|name| name == variable) {
                return true;
            }
            index += 2;
            continue;
        }
        if prefix[index]
            .split_once('=')
            .is_some_and(|(name, _)| name == variable)
        {
            return true;
        }
        index += 1;
    }
    false
}

/// An `opencode` profile command as `OpenCode` 2 runs it: its root command
/// rejects `--agent`, `--model` and `-m`, so the selection travels as an inline
/// config layer (which outranks a project `opencode.json`, measured 2026-10-29)
/// and the rest of the command runs `--standalone`, on this seat's own config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenCodeLaunch {
    /// The `OPENCODE_CONFIG_CONTENT` body; none for a bare command.
    pub(crate) inline: Option<String>,
    /// Its words before the executable; ae's own `env` leads a profile with none.
    pub(crate) prefix: String,
    /// From the executable on, minus its agent and model words, `--standalone` last.
    pub(crate) runtime: String,
}

/// Why one word after the executable has no `OpenCode` 2 translation.
fn opencode_refused_word(word: &str) -> Option<&'static str> {
    match word {
        "--" => return Some("a `--` operand separator"),
        "mini" => return Some("the word `mini`"),
        _ => {}
    }
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    match name {
        "--variant" => Some("--variant (a `run` flag, not the TUI's)"),
        "--server" => Some("--server (ae launches standalone)"),
        _ if word.starts_with("--standalone") && word != "--standalone" => {
            Some("an attached --standalone form")
        }
        _ if word.starts_with("-m") && word != "-m" => {
            Some("an attached -m value (write `-m VALUE`)")
        }
        _ => None,
    }
}

/// The ONE value of the `names` flag, `None` when absent.
fn opencode_flag(command: &SimpleCommand, names: &[&str]) -> Result<Option<String>, String> {
    match sole_flag(command, names) {
        Ok(flag)
            if flag.value.is_empty()
                || flag.value.contains(|c: char| c.is_control() || c == '$') =>
        {
            Err(format!(
                "{} has an empty, control-character or `$` value",
                flag.name
            ))
        }
        Ok(flag) => Ok(Some(flag.value)),
        Err(ModelFlagError::Absent) => Ok(None),
        Err(other) => Err(format!("{}: {}", names[0], other.line())),
    }
}

/// Translate one profile command for `OpenCode` 2, or say why ae will not launch
/// it: nothing is guessed, and a refusal writes and runs nothing.
pub(crate) fn opencode_launch(cmd: &str) -> Result<OpenCodeLaunch, String> {
    let command =
        lex_simple_command(cmd).map_err(|why| format!("the profile command has {why}"))?;
    for variable in ["OPENCODE_CONFIG", "OPENCODE_CONFIG_CONTENT"] {
        if prefix_mentions(&command, variable) {
            return Err(format!(
                "the profile command sets or unsets {variable}, which ae owns"
            ));
        }
    }
    let operands = command
        .word_values
        .iter()
        .skip(command.binary_index + 1)
        .map(String::as_str);
    if let Some(why) = operands.clone().find_map(opencode_refused_word) {
        return Err(format!("the profile command carries {why}"));
    }
    let standalone = operands.filter(|word| *word == "--standalone").count();
    if standalone > 1 {
        return Err("the profile command carries --standalone more than once".to_owned());
    }
    let agent = opencode_flag(&command, &["--agent"])?;
    let model = opencode_flag(&command, &["--model", "-m"])?;
    if model.is_some() && agent.is_none() {
        return Err(
            "--model needs an explicit `--agent <name>`: OpenCode 2 reads the model from its agent"
                .to_owned(),
        );
    }
    let at = launch_binary(&command).span.0;
    let (head, _) = split_flag_pairs(&cmd[at..], &["--agent", "--model", "-m"]);
    let inline = agent.map(|agent| {
        let mut fields = vec![("default_agent", Value::str(&agent))];
        if let Some(model) = &model {
            let selected = Value::obj([("model", Value::str(model))]);
            fields.push(("model", Value::str(model)));
            fields.push(("agents", Value::obj([(agent, selected)])));
        }
        Value::obj(fields).render()
    });
    let runtime = format!(
        "{head}{}",
        if standalone == 1 { "" } else { " --standalone" }
    );
    let own = command.word_values.first().is_none_or(|word| word != "env");
    let prefix = format!("{}{}", if own { "env " } else { "" }, &cmd[..at]);
    Ok(OpenCodeLaunch {
        inline,
        prefix,
        runtime,
    })
}

/// The model an `OpenCode` profile command requests when that model word
/// carries a `#`, exactly as the launch translation reads it, else `None`.
///
/// `ae doctor` quotes it beside the profile so a variant request is visible. The
/// value is the whole opaque model word after quote resolution: ae never splits
/// it at the `#` or judges what follows. Another tool's command, a model with
/// no `#` and every command the launch translation refuses all give `None`, so
/// a profile this names is one ae would launch. The tool check is the adapter's
/// config-file channel, the channel whose profile commands the launch
/// translation reads.
#[must_use]
pub fn requested_model(cmd: &str) -> Option<String> {
    if !ToolKind::from_cmd(cmd).needs_generated_context() {
        return None;
    }
    opencode_launch(cmd).ok()?;
    let command = lex_simple_command(cmd).ok()?;
    let model = opencode_flag(&command, &["--model", "-m"]).ok()??;
    model.contains('#').then_some(model)
}

/// The whole `--model` / `-m` value of a simple profile command, or `None`:
/// absent, repeated, empty, control-character or `$` valued, or not one simple
/// command. A reading of the words only; it judges nothing about the tool or
/// the model.
#[must_use]
pub fn model_word(cmd: &str) -> Option<String> {
    let command = lex_simple_command(cmd).ok()?;
    opencode_flag(&command, &["--model", "-m"]).ok()?
}

/// The config home a resolved launch command will give its tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A verified absolute config-home path.
    Path(PathBuf),
    /// Neither the account variable nor an effective `HOME` exists.
    Absent,
    /// The command names a value ae cannot safely use as a config home.
    Unknown(String),
}

/// The effective store plus how the command selected it.
///
/// Claude distinguishes an unset account variable from one explicitly set to
/// its default directory, so callers that persist identity must keep this bit.
pub(crate) struct ConfigHomeResolution {
    pub(crate) home: Resolved,
    pub(crate) base: Resolved,
    pub(crate) explicit: bool,
}

impl Resolved {
    /// Stable spelling for a persisted `config_home.<slot>` row.
    #[must_use]
    pub fn record_value(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Absent => "absent".to_owned(),
            Self::Unknown(_) => "unknown".to_owned(),
        }
    }

    /// Short human spelling used when current config differs from a seat's
    /// retained conversation store.
    #[must_use]
    pub fn shown(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Absent => "absent".to_owned(),
            Self::Unknown(reason) => format!("unknown ({reason})"),
        }
    }
}

/// Resolve the config home the direct executor will expose to `tool`.
///
/// The injected lookup is the pane's inherited environment. Profile-prefix
/// assignments are layered over it with the same ordering as `_run`: clear,
/// unsets, then assignments. Parameter expansion happens once while words are
/// split; the resulting values are never expanded again.
#[must_use]
pub fn config_home(
    cmd: &ResolvedCommand,
    tool: ToolKind,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Resolved {
    config_home_resolution(cmd, tool, lookup).home
}

/// Resolve the store and preserve whether the tool-specific variable selected
/// it. `_run` records that mode so a resume cannot switch Claude state files.
pub(crate) fn config_home_resolution(
    cmd: &ResolvedCommand,
    tool: ToolKind,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> ConfigHomeResolution {
    let adapter = tool.adapter();
    let (Some(variable), Some(default)) = (adapter.config_home_env, adapter.config_home_default)
    else {
        return ConfigHomeResolution {
            home: Resolved::Absent,
            base: Resolved::Absent,
            explicit: false,
        };
    };
    let environment = match command_environment(cmd, lookup) {
        Ok(environment) => environment,
        Err(why) => {
            return ConfigHomeResolution {
                home: Resolved::Unknown(why.clone()),
                base: Resolved::Unknown(why),
                explicit: false,
            };
        }
    };
    let base = effective_home(&environment, lookup);
    if let Some(value) = environment.value(variable, lookup) {
        return ConfigHomeResolution {
            home: absolute_value(variable, &value),
            base,
            explicit: true,
        };
    }
    let home = default_home(&base, default);
    ConfigHomeResolution {
        home,
        base,
        explicit: false,
    }
}

/// Whether `cmd` runs its tool under the HOME `lookup` names: no prefix assigns,
/// unsets or clears it. A command that does not parse fails closed.
pub(crate) fn inherits_home(
    cmd: &ResolvedCommand,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let inherited = lookup("HOME").map(|home| absolute_value("HOME", &home));
    command_environment(cmd, lookup).is_ok_and(|environment| {
        matches!(inherited, Some(Resolved::Path(_)))
            && Some(effective_home(&environment, lookup)) == inherited
    })
}

struct CommandEnvironment {
    clear: bool,
    unset: Vec<String>,
    assignments: Vec<(String, String)>,
}

impl CommandEnvironment {
    fn value(&self, name: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        if let Some((_, value)) = self
            .assignments
            .iter()
            .rev()
            .find(|(candidate, _)| candidate == name)
        {
            return Some(value.clone());
        }
        if self.clear || self.unset.iter().any(|candidate| candidate == name) {
            None
        } else {
            lookup(name)
        }
    }
}

fn command_environment(
    cmd: &ResolvedCommand,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<CommandEnvironment, String> {
    let words = crate::words::split_words(cmd.as_str(), &|name| lookup(name))?;
    let mut index = 0;
    let mut clear = false;
    let mut unset: Vec<String> = Vec::new();
    let mut assignments: Vec<(String, String)> = Vec::new();
    while words.get(index).is_some_and(|word| word.assignment) {
        if let Some((name, value)) = words[index].value.split_once('=') {
            assignments.push((name.to_owned(), value.to_owned()));
        }
        index += 1;
    }
    if words.get(index).is_some_and(|word| word.value == "env") {
        index += 1;
        while let Some(word) = words.get(index) {
            match word.value.as_str() {
                "-i" => {
                    clear = true;
                    index += 1;
                }
                "-u" => {
                    let Some(name) = words.get(index + 1) else {
                        return Err("env -u has no variable name".to_owned());
                    };
                    unset.push(name.value.clone());
                    index += 2;
                }
                value if is_assignment(value) => {
                    if let Some((name, value)) = value.split_once('=') {
                        assignments.push((name.to_owned(), value.to_owned()));
                    }
                    index += 1;
                }
                _ => break,
            }
        }
    }
    Ok(CommandEnvironment {
        clear,
        unset,
        assignments,
    })
}

pub(crate) fn grok_home(
    cmd: &ResolvedCommand,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    let env = command_environment(cmd, lookup).ok()?;
    let path = match env.value("GROK_HOME", lookup) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(env.value("HOME", lookup)?).join(".grok"),
    };
    path.is_absolute().then_some(path)
}

fn effective_home(
    environment: &CommandEnvironment,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Resolved {
    let home = environment.value("HOME", lookup);
    let Some(home) = home else {
        return Resolved::Absent;
    };
    absolute_value("HOME", &home)
}

fn default_home(base: &Resolved, default: &str) -> Resolved {
    match base {
        Resolved::Path(home) => Resolved::Path(home.join(default)),
        other => other.clone(),
    }
}

fn absolute_value(variable: &str, value: &str) -> Resolved {
    if value.is_empty() {
        return Resolved::Unknown(format!("{variable} is empty or unresolved"));
    }
    let path = Path::new(value);
    if !path.is_absolute() {
        return Resolved::Unknown(format!("{variable} is not an absolute path: {value}"));
    }
    Resolved::Path(path.to_path_buf())
}

/// A word the lexer built: the raw source span and its quote-resolved value.
struct Word {
    /// Byte-exact raw source of the word.
    raw: String,
    /// Char index where this word starts in the source.
    start: usize,
    /// Char index one past this word's last char.
    end: usize,
    /// The word with quotes and escapes resolved.
    unquoted: String,
    /// A leading `NAME=value` assignment (decided on the RAW word, so a quoted
    /// `'A=1'` is a command word, as in bash).
    assignment: bool,
}

/// Enforce the one-simple-command grammar over the WHOLE line: optional leading
/// `NAME=value` assignments, then exactly one argv vector of words.
///
/// # Errors
///
/// The first [`Refusal`] met, left to right.
pub fn lex_simple_command(cmd: &str) -> Result<SimpleCommand, Refusal> {
    let chars: Vec<char> = cmd.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut lexed: Vec<Word> = Vec::new();
    loop {
        while i < n && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let wstart = i;
        let (unquoted, end) = scan_word(&chars, wstart)?;
        i = end;
        let raw: String = chars[wstart..i].iter().collect();
        let assignment = lexed.iter().all(|w| w.assignment) && is_assignment(&raw);
        lexed.push(Word {
            raw,
            start: wstart,
            end: i,
            unquoted,
            assignment,
        });
    }
    let argv_start = lexed
        .iter()
        .position(|w| !w.assignment)
        .unwrap_or(lexed.len());
    if argv_start >= lexed.len() {
        return Err(Refusal::NoCommand);
    }
    let assignments: Vec<String> = lexed[..argv_start].iter().map(|w| w.raw.clone()).collect();
    let words: Vec<String> = lexed[argv_start..].iter().map(|w| w.raw.clone()).collect();
    // Byte-exact spans: slice the ORIGINAL source from the first word's start to
    // the last word's end, so tabs and runs of spaces between words survive.
    let span = |slice: &[Word]| -> String {
        match (slice.first(), slice.last()) {
            (Some(first), Some(last)) => chars[first.start..last.end].iter().collect(),
            _ => String::new(),
        }
    };
    let assign_span = span(&lexed[..argv_start]);
    let argv_span = span(&lexed[argv_start..]);
    let binary_index = launch_binary_index(&lexed[argv_start..]).ok_or(Refusal::NoCommand)?;
    let binary_word = &lexed[argv_start + binary_index];
    let binary = binary_word
        .unquoted
        .rsplit('/')
        .next()
        .unwrap_or(&binary_word.unquoted)
        .to_owned();
    let offsets: Vec<usize> = cmd.char_indices().map(|(byte, _)| byte).collect();
    let byte_at = |char_index: usize| offsets.get(char_index).copied().unwrap_or(cmd.len());
    Ok(SimpleCommand {
        assignments,
        words,
        assign_span,
        argv_span,
        binary,
        word_values: lexed[argv_start..]
            .iter()
            .map(|word| word.unquoted.clone())
            .collect(),
        word_spans: lexed[argv_start..]
            .iter()
            .map(|word| (byte_at(word.start), byte_at(word.end)))
            .collect(),
        binary_index,
        binary_span: (byte_at(binary_word.start), byte_at(binary_word.end)),
    })
}

/// Scan ONE word from `chars` starting at `start` (which is not whitespace),
/// returning its quote-resolved value and the index one past its last char.
fn scan_word(chars: &[char], start: usize) -> Result<(String, usize), Refusal> {
    let n = chars.len();
    let mut i = start;
    let mut unquoted = String::new();
    let mut quote: Option<char> = None;
    let mut at_word_start = true;
    while i < n {
        let ch = chars[i];
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    unquoted.push(ch);
                }
            }
            Some(_) => {
                // Double quotes keep substitution ACTIVE (measured:
                // "$(printf X)" runs), so it is refused here too; only a
                // single-quoted or escaped form is plain bytes.
                if ch == '\\' {
                    let Some(&next) = chars.get(i + 1) else {
                        return Err(Refusal::TrailingBackslash);
                    };
                    // In "…" bash keeps `\` literal except before " \ $ ` .
                    match next {
                        '"' | '\\' | '$' | '`' => unquoted.push(next),
                        _ => {
                            unquoted.push('\\');
                            unquoted.push(next);
                        }
                    }
                    i += 1;
                } else if ch == '"' {
                    quote = None;
                } else if ch == '`' {
                    return Err(Refusal::Substitution("`".to_owned()));
                } else if ch == '$' && chars.get(i + 1) == Some(&'(') {
                    return Err(Refusal::Substitution("$(".to_owned()));
                } else if ch == '$' && chars.get(i + 1) == Some(&'{') {
                    i = scan_param_expansion(chars, i)?;
                    // Scan lands on the closing `}`; push the whole span raw.
                    unquoted.push('$');
                } else {
                    unquoted.push(ch);
                }
            }
            None => match ch {
                '\\' => {
                    let Some(&next) = chars.get(i + 1) else {
                        return Err(Refusal::TrailingBackslash);
                    };
                    unquoted.push(next);
                    i += 1;
                }
                '\'' | '"' => quote = Some(ch),
                ' ' | '\t' => break,
                ';' | '&' | '|' | '\n' => {
                    return Err(Refusal::ControlOperator(ch.to_string()));
                }
                '#' if at_word_start => return Err(Refusal::Comment),
                '<' | '>' => return Err(Refusal::Redirection(ch.to_string())),
                '`' => return Err(Refusal::Substitution("`".to_owned())),
                '$' if chars.get(i + 1) == Some(&'(') => {
                    return Err(Refusal::Substitution("$(".to_owned()));
                }
                '$' if chars.get(i + 1) == Some(&'{') => {
                    // Parameter expansion `${…}`: scan to its matching close,
                    // refusing an active `$(`/backtick nested inside it.
                    i = scan_param_expansion(chars, i)?;
                    unquoted.push('$');
                }
                '(' | ')' | '{' | '}' => return Err(Refusal::Grouping(ch.to_string())),
                _ => unquoted.push(ch),
            },
        }
        at_word_start = false;
        i += 1;
    }
    if quote.is_some() {
        return Err(Refusal::UnterminatedQuote);
    }
    Ok((unquoted, i))
}

/// Scan a `${…}` parameter expansion starting at the `$`, returning the index
/// of its closing `}`.
///
/// The grammar is [`crate::words::scan_param`]'s and this is only its refusal
/// vocabulary: the module that RUNS a launch command and the one that VALIDATES
/// it must accept the same spans, or a profile plans green and exits 1 in its
/// own pane.
fn scan_param_expansion(chars: &[char], dollar: usize) -> Result<usize, Refusal> {
    use crate::words::ParamFault;

    crate::words::scan_param(chars, dollar)
        .map(|param| param.close)
        .map_err(|fault| match fault {
            ParamFault::Substitution(op) => Refusal::Substitution(op),
            ParamFault::Unclosed => Refusal::Grouping("${".to_owned()),
            ParamFault::Unsupported => Refusal::Parameter,
        })
}

/// The harness word an argv actually runs: a contextual `env` prefix (its `-i`,
/// `-u NAME` options and `VAR=value` words) is peeled, then the next word is
/// the binary, quoting resolved and path stripped.
fn launch_binary_index(argv: &[Word]) -> Option<usize> {
    let unq: Vec<&str> = argv.iter().map(|w| w.unquoted.as_str()).collect();
    let mut i = 0;
    if unq.first() == Some(&"env") {
        i = 1;
        while i < unq.len() {
            match unq[i] {
                "-i" => i += 1,
                "-u" => i += 2,
                w if is_assignment(w) => i += 1,
                _ => break,
            }
        }
    }
    let word = unq.get(i).copied().unwrap_or("");
    if word.is_empty() || word.rsplit('/').next().unwrap_or(word).is_empty() {
        None
    } else {
        Some(i)
    }
}

#[cfg(test)]
#[path = "launch_cmd_glmvariant_spec.rs"]
mod glmvariant_spec;

#[cfg(test)]
#[path = "launch_cmd_birth_spec.rs"]
mod birth_spec;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        FollowRefusal, Refusal, Resolved, Split, ToolKind, config_home, config_home_resolution,
        followed_pin_in, lex_simple_command, model_flag_value, replace_model_flag, split_binary,
    };

    fn bin(cmd: &str) -> Option<String> {
        split_binary(cmd).map(|s| s.binary_name().to_owned())
    }

    #[test]
    fn the_live_profile_shapes_classify_as_the_frozen_bash_does() {
        // Every shape in the operator's live config (2026-09-02), plus the
        // README's identity pattern.
        let cases = [
            (
                "claude --permission-mode bypassPermissions --model opus[1m]",
                "claude",
                ToolKind::Claude,
            ),
            (
                "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
                "codex",
                ToolKind::Codex,
            ),
            (
                "CLAUDE_CONFIG_DIR=$HOME/.claude-work claude --permission-mode bypassPermissions --model fable --effort xhigh",
                "claude",
                ToolKind::Claude,
            ),
            (
                "grok --always-approve -m grok-4.6 --effort high",
                "grok",
                ToolKind::Grok,
            ),
            ("muse --model muse-code", "muse", ToolKind::Muse),
            (
                "opencode -m google/gemini-3-pro-preview",
                "opencode",
                ToolKind::OpenCode,
            ),
            (
                "gemini --yolo -m gemini-2.5-pro",
                "gemini",
                ToolKind::Gemini,
            ),
            // The operator's live agy profile (2026-09-04).
            ("agy --dangerously-skip-permissions", "agy", ToolKind::Agy),
            // The env launcher and its two option shapes.
            (
                "env OPENCODE_CONFIG=/x/y.json opencode",
                "opencode",
                ToolKind::OpenCode,
            ),
            ("env -u FOO claude", "claude", ToolKind::Claude),
            (
                "env -i A=1 B=2 /opt/homebrew/bin/codex -a never",
                "codex",
                ToolKind::Codex,
            ),
            // Quoting around the binary word resolves; the path is stripped.
            (
                "'/Applications/Some Dir/claude' --x",
                "claude",
                ToolKind::Claude,
            ),
            ("\"$HOME/bin/grok\" --effort high", "grok", ToolKind::Grok),
            ("X='a b' claude", "claude", ToolKind::Claude),
            // The tail is not lexed: a backslash inside a comment is fine.
            ("codex --yolo # note\\", "codex", ToolKind::Codex),
            ("mytool --flag", "mytool", ToolKind::Unknown),
        ];
        for (cmd, want_bin, want_kind) in cases {
            assert_eq!(bin(cmd).as_deref(), Some(want_bin), "{cmd:?}");
            assert_eq!(ToolKind::from_cmd(cmd), want_kind, "{cmd:?}");
        }
    }

    #[test]
    fn malformed_or_prefix_only_lines_have_no_binary() {
        // Fail toward unknown: an unterminated quote, a trailing bare
        // backslash, and nothing but prefix words.
        for cmd in [
            "'claude --x",
            "\"claude",
            "claude\\",
            "A=1\\",
            "",
            "   ",
            "env",
            "env -i A=1",
            "env -u",
            "A=1 B=2",
            "\"$HOME/bin\\",
        ] {
            assert_eq!(split_binary(cmd), None, "{cmd:?}");
            assert_eq!(ToolKind::from_cmd(cmd), ToolKind::Unknown, "{cmd:?}");
        }
    }

    #[test]
    fn the_split_keeps_prefix_and_tail_verbatim() {
        let split = split_binary("A=1  env -u B\t'/p q/claude' --model x  ").unwrap();
        assert_eq!(
            split,
            Split {
                prefix: "A=1  env -u B\t".to_owned(),
                binary_raw: "'/p q/claude'".to_owned(),
                binary: "/p q/claude".to_owned(),
                rest: " --model x  ".to_owned(),
            }
        );
        assert_eq!(split.binary_name(), "claude");
        // Double-quote escapes: only the four bytes and a newline are special.
        let split = split_binary("\"a\\$b\\\"c\\\\d\\x\" tail").unwrap();
        assert_eq!(split.binary, "a$b\"c\\d\\x");
        assert_eq!(split.rest, " tail");
        // `-u` consumes exactly one word, whatever it looks like.
        assert_eq!(bin("env -u claude codex"), Some("codex".to_owned()));
        // `-i` consumes none.
        assert_eq!(bin("env -i claude"), Some("claude".to_owned()));
        // Characters are characters, not bytes.
        assert_eq!(bin("Ä=ö  cödex --x"), Some("cödex".to_owned()));
    }

    #[test]
    fn tool_kind_spellings_are_the_frozen_ones() {
        for (kind, text) in [
            (ToolKind::Claude, "claude"),
            (ToolKind::Codex, "codex"),
            (ToolKind::Gemini, "gemini"),
            (ToolKind::Agy, "agy"),
            (ToolKind::Grok, "grok"),
            (ToolKind::Muse, "muse"),
            (ToolKind::OpenCode, "opencode"),
            (ToolKind::Unknown, "unknown"),
        ] {
            assert_eq!(kind.as_str(), text);
            assert_eq!(
                ToolKind::from_binary_name(text),
                if text == "unknown" {
                    ToolKind::Unknown
                } else {
                    kind
                }
            );
        }
        // `pane_current_command` reports `opencode.exe` for the bun launcher —
        // that is a PANE fact, not a command-line one; the lexer sees the
        // command as written.
        assert_eq!(
            ToolKind::from_binary_name("opencode.exe"),
            ToolKind::Unknown
        );
    }

    #[test]
    fn the_live_profile_shapes_are_one_simple_command() {
        let cases: [(&str, &[&str], usize, &str, ToolKind); 8] = [
            (
                "claude --permission-mode bypassPermissions --model opus[1m]",
                &[],
                5,
                "claude",
                ToolKind::Claude,
            ),
            (
                "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
                &[],
                6,
                "codex",
                ToolKind::Codex,
            ),
            (
                "CLAUDE_CONFIG_DIR=$HOME/.claude-work claude --permission-mode bypassPermissions --model fable --effort xhigh",
                &["CLAUDE_CONFIG_DIR=$HOME/.claude-work"],
                7,
                "claude",
                ToolKind::Claude,
            ),
            (
                "grok --always-approve -m grok-4.6 --effort high",
                &[],
                6,
                "grok",
                ToolKind::Grok,
            ),
            (
                "opencode -m google/gemini-3-pro-preview",
                &[],
                3,
                "opencode",
                ToolKind::OpenCode,
            ),
            (
                "A=1 B='x y' env -u C \"${HOME}/bin/claude\" --model ~/m",
                &["A=1", "B='x y'"],
                6,
                "claude",
                ToolKind::Claude,
            ),
            // Quoted forms of every refused character are plain bytes.
            (
                r#"claude --x '# ; | > && $(x) `y` ( ) { }' "a;b|c" \; \#"#,
                &[],
                6,
                "claude",
                ToolKind::Claude,
            ),
            ("codex -c 'k=v'", &[], 3, "codex", ToolKind::Codex),
        ];
        for (cmd, assignments, words, binary, tool) in cases {
            let sc = lex_simple_command(cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
            assert_eq!(sc.assignments, assignments, "{cmd:?}");
            assert_eq!(sc.words.len(), words, "{cmd:?}: {:?}", sc.words);
            assert_eq!(sc.binary, binary, "binary of {cmd:?}");
            assert_eq!(sc.tool(), tool, "tool of {cmd:?}");
            // The spans recompose the source: assign + one space (if any) + argv.
            let recomposed = if sc.assign_span.is_empty() {
                sc.argv_span.clone()
            } else {
                format!("{} {}", sc.assign_span, sc.argv_span)
            };
            assert!(
                cmd.contains(&sc.argv_span),
                "argv_span is a source slice: {cmd:?}"
            );
            let _ = recomposed;
        }
    }

    #[test]
    fn a_contextual_env_prefix_with_nothing_after_it_is_no_command() {
        // Colead round-2 IMPORTANT-2: the peel must not yield an empty binary.
        for cmd in [
            "env",
            "env -i",
            "env -u FOO",
            "env A=1",
            "env -i A=1 -u B",
            "''",
            "env ''",
        ] {
            assert_eq!(lex_simple_command(cmd), Err(Refusal::NoCommand), "{cmd:?}");
        }
        // Controls: a prefix followed by a word is that word.
        assert_eq!(lex_simple_command("env -i x").unwrap().binary, "x");
        assert_eq!(lex_simple_command("env A=1 ./y").unwrap().binary, "y");
    }

    #[test]
    fn the_launch_binary_comes_from_the_validated_parse_not_the_frozen_heuristic() {
        // Colead P2 IMPORTANT-2: split_binary skips ANY `=`-word, so it labels
        // these as the wrong tool; the validated parse takes the real command word.
        for (cmd, binary, tool) in [
            ("--flag=foo claude", "--flag=foo", ToolKind::Unknown),
            ("A=1 -i claude", "-i", ToolKind::Unknown),
            (
                "env OPENCODE_CONFIG=/x/y.json opencode",
                "opencode",
                ToolKind::OpenCode,
            ),
            ("env -u FOO -i claude", "claude", ToolKind::Claude),
            (
                "env A=1 B=2 /opt/bin/codex -a never",
                "codex",
                ToolKind::Codex,
            ),
            ("'/Apps/My Dir/claude' --x", "claude", ToolKind::Claude),
        ] {
            let sc = lex_simple_command(cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
            assert_eq!(sc.binary, binary, "binary of {cmd:?}");
            assert_eq!(sc.tool(), tool, "tool of {cmd:?}");
        }
    }

    #[test]
    fn byte_exact_spans_survive_tabs_and_runs_of_spaces() {
        // Colead P2 IMPORTANT-1: the spans are the exact source, not rejoined.
        let sc = lex_simple_command("A=1	B=2   claude   --model	x").unwrap();
        assert_eq!(sc.assign_span, "A=1	B=2");
        assert_eq!(sc.argv_span, "claude   --model	x");
        let sc = lex_simple_command("claude --x").unwrap();
        assert_eq!(sc.assign_span, "");
        assert_eq!(sc.argv_span, "claude --x");
        // A quoted assignment is a command word, so the argv span starts there.
        let sc = lex_simple_command("'A=1' claude").unwrap();
        assert_eq!(sc.assign_span, "");
        assert_eq!(sc.argv_span, "'A=1' claude");
    }

    #[test]
    fn the_option_scope_ends_at_the_first_bare_double_dash_operand() {
        for (cmd, scope) in [
            ("claude --model a", "claude --model a"),
            ("claude -- --model=a", "claude"),
            ("A=-- env -i claude -p '--' x -- y", "A=-- env -i claude -p"),
            ("claude --x=-- ---", "claude --x=-- ---"),
            ("claude; -- x", "claude; -- x"),
        ] {
            assert_eq!(super::option_scope(cmd), scope, "{cmd:?}");
        }
    }

    #[test]
    fn the_parameter_grammar_is_the_one_the_runner_can_expand() {
        // `${VAR}` is parameter expansion, not grouping, and `$VAR` is fine.
        assert!(lex_simple_command("claude --dir ${HOME}/x --y $Y").is_ok());
        // The four conditional forms `crate::words` DOES expand stay accepted…
        for cmd in [
            "claude ${X:-default}",
            "claude ${X-default}",
            "claude ${X:+alternate}",
            "claude ${X+alternate}",
        ] {
            assert!(lex_simple_command(cmd).is_ok(), "{cmd:?}");
        }
        // …and colead Z2 BLOCKER-3, the validator half: a form the runner
        // cannot expand is refused HERE, at plan time, where the operator can
        // still fix the profile — never accepted here and refused there.
        for cmd in [
            "claude ${OUTER${INNER}}",
            "claude ${24}fallback",
            "claude ${X:=assign}",
            "claude ${X:?fail}",
            "claude ${#X}",
            "claude ${X#prefix}",
            "claude ${X/a/b}",
        ] {
            assert_eq!(lex_simple_command(cmd), Err(Refusal::Parameter), "{cmd:?}");
        }
        // An unclosed `${` is still grouping, not a parameter form.
        assert_eq!(
            lex_simple_command("claude ${HOME"),
            Err(Refusal::Grouping("${".to_owned()))
        );
    }

    #[test]
    fn anything_but_one_simple_command_is_refused_with_its_reason() {
        let cases = [
            ("claude --x # note", Refusal::Comment),
            (
                "claude ; rm -rf x",
                Refusal::ControlOperator(";".to_owned()),
            ),
            ("claude & ", Refusal::ControlOperator("&".to_owned())),
            ("claude && codex", Refusal::ControlOperator("&".to_owned())),
            ("claude || codex", Refusal::ControlOperator("|".to_owned())),
            ("claude | tee log", Refusal::ControlOperator("|".to_owned())),
            ("claude\ncodex", Refusal::ControlOperator("\n".to_owned())),
            ("claude > out", Refusal::Redirection(">".to_owned())),
            ("claude 2>err", Refusal::Redirection(">".to_owned())),
            ("claude >> out", Refusal::Redirection(">".to_owned())),
            ("claude < in", Refusal::Redirection("<".to_owned())),
            ("claude <(x)", Refusal::Redirection("<".to_owned())),
            ("claude $(which x)", Refusal::Substitution("$(".to_owned())),
            ("claude `which x`", Refusal::Substitution("`".to_owned())),
            // Active inside double quotes too (measured).
            (
                "claude \"$(printf X)\"",
                Refusal::Substitution("$(".to_owned()),
            ),
            ("claude \"a `x` b\"", Refusal::Substitution("`".to_owned())),
            ("(claude)", Refusal::Grouping("(".to_owned())),
            ("{ claude; }", Refusal::Grouping("{".to_owned())),
            (
                "claude --model opus{1,2}",
                Refusal::Grouping("{".to_owned()),
            ),
            ("'claude", Refusal::UnterminatedQuote),
            ("claude \"x", Refusal::UnterminatedQuote),
            ("claude\\", Refusal::TrailingBackslash),
            ("claude \"a\\", Refusal::TrailingBackslash),
            ("", Refusal::NoCommand),
            ("   ", Refusal::NoCommand),
            ("A=1 B=2", Refusal::NoCommand),
        ];
        for (cmd, want) in cases {
            assert_eq!(lex_simple_command(cmd), Err(want), "{cmd:?}");
        }
        // An active substitution nested in ${…} is refused
        // (bash runs it — measured X=HIT reaches env), quoted or not.
        assert_eq!(
            lex_simple_command("X=${X:-$(printf HIT)} claude"),
            Err(Refusal::Substitution("$(".to_owned()))
        );
        assert_eq!(
            lex_simple_command("claude ${X:-`id`}"),
            Err(Refusal::Substitution("`".to_owned()))
        );
        assert_eq!(
            lex_simple_command("claude \"${X:-$(id)}\""),
            Err(Refusal::Substitution("$(".to_owned()))
        );
        // Colead round-2 BLOCKER-1: process substitution nested in ${…} runs
        // too (measured: `${X:-<(printf HIT)}` then `cat "$X"` prints HIT).
        assert_eq!(
            lex_simple_command("X=${X:-<(printf HIT)} claude"),
            Err(Refusal::Substitution("<(".to_owned()))
        );
        assert_eq!(
            lex_simple_command("claude ${X:->(consumer)}"),
            Err(Refusal::Substitution(">(".to_owned()))
        );
        assert_eq!(
            lex_simple_command("claude \"${X:-<(id)}\""),
            Err(Refusal::Substitution("<(".to_owned()))
        );
        // Escaped and single-quoted forms are plain bytes — controls.
        assert!(lex_simple_command(r"claude ${X:-\<(x)}").is_ok());
        assert!(lex_simple_command("claude '${X:-<(x)}'").is_ok());
        assert!(
            lex_simple_command("claude ${X:-a<b}").is_ok(),
            "a bare < is a byte here"
        );
        // A word that merely CONTAINS `#` is not a comment.
        assert!(lex_simple_command("claude --tag a#b").is_ok());
        // Single-quoted or escaped substitution syntax is plain bytes; the
        // double-quoted form is not (see the refusals above).
        assert!(lex_simple_command("claude '$(x)' '`y`' \\$\\(z\\) \\`w\\`").is_ok());
        // An escaped `$` before a bare `(` is still a bare `(` — invalid shell,
        // refused as grouping (bash: syntax error near unexpected token `(`).
        assert_eq!(
            lex_simple_command("claude \\$(z)"),
            Err(Refusal::Grouping("(".to_owned()))
        );
        assert!(lex_simple_command("claude \"${HOME}/x\" \"\\$(no)\"").is_ok());
        // A quoted assignment is a command word, as in bash.
        assert_eq!(
            lex_simple_command("'A=1' claude").unwrap().words,
            ["'A=1'", "claude"]
        );
    }

    #[test]
    fn config_home_obeys_the_executor_environment_order() {
        let resolve = |command: &str, tool: ToolKind, inherited: &[(&str, &str)]| {
            let command = crate::config::IdentityConfig::resolved_snapshot(command);
            config_home(&command, tool, &|name| {
                inherited
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };
        let home = [("HOME", "/pane"), ("CODEX_HOME", "/inherited/codex")];
        assert_eq!(
            resolve("codex", ToolKind::Codex, &home),
            Resolved::Path(PathBuf::from("/inherited/codex"))
        );
        assert_eq!(
            resolve("HOME=/other codex", ToolKind::Codex, &home),
            Resolved::Path(PathBuf::from("/inherited/codex")),
            "the inherited account variable still outranks HOME"
        );
        assert_eq!(
            resolve("HOME=/other codex", ToolKind::Codex, &[("HOME", "/pane")]),
            Resolved::Path(PathBuf::from("/other/.codex")),
            "a prefix HOME selects the default store when no account variable exists"
        );
        assert_eq!(
            resolve(
                "env -u CODEX_HOME HOME=/other codex",
                ToolKind::Codex,
                &home
            ),
            Resolved::Path(PathBuf::from("/other/.codex"))
        );
        assert_eq!(
            resolve("env -i CODEX_HOME=/explicit codex", ToolKind::Codex, &home),
            Resolved::Path(PathBuf::from("/explicit"))
        );
        assert_eq!(
            resolve("env -i codex", ToolKind::Codex, &home),
            Resolved::Absent
        );
        assert_eq!(
            resolve("CODEX_HOME=relative codex", ToolKind::Codex, &home),
            Resolved::Unknown("CODEX_HOME is not an absolute path: relative".to_owned())
        );
        assert_eq!(
            resolve("CODEX_HOME=$MISSING codex", ToolKind::Codex, &home),
            Resolved::Unknown("CODEX_HOME is empty or unresolved".to_owned())
        );
        assert_eq!(
            resolve(
                "CLAUDE_CONFIG_DIR=${ACCOUNT} claude",
                ToolKind::Claude,
                &[("HOME", "/pane"), ("ACCOUNT", "/accounts/claude")]
            ),
            Resolved::Path(PathBuf::from("/accounts/claude"))
        );

        let command = crate::config::IdentityConfig::resolved_snapshot("HOME=/other codex");
        let implicit = config_home_resolution(&command, ToolKind::Codex, &|name| {
            (name == "HOME").then(|| "/pane".to_owned())
        });
        assert_eq!(
            implicit.home,
            Resolved::Path(PathBuf::from("/other/.codex"))
        );
        assert_eq!(implicit.base, Resolved::Path(PathBuf::from("/other")));
        assert!(!implicit.explicit);

        let command = crate::config::IdentityConfig::resolved_snapshot(
            "HOME=/other CODEX_HOME=/account codex",
        );
        let explicit = config_home_resolution(&command, ToolKind::Codex, &|_| None);
        assert_eq!(explicit.home, Resolved::Path(PathBuf::from("/account")));
        assert_eq!(explicit.base, Resolved::Path(PathBuf::from("/other")));
        assert!(explicit.explicit);
    }

    #[test]
    fn only_a_command_that_keeps_the_callers_home_inherits_it() {
        let pane = |name: &str| (name == "HOME").then(|| "/pane".to_owned());
        for (text, inherits) in [
            ("agy --model gemini", true),
            ("FOO=1 agy", true),
            ("HOME=/x agy", false),
            ("env -i agy", false),
            ("env -u HOME agy", false),
            ("agy 'unterminated", false),
        ] {
            let command = crate::config::IdentityConfig::resolved_snapshot(text);
            assert_eq!(super::inherits_home(&command, &pane), inherits, "{text}");
        }
        let plain = crate::config::IdentityConfig::resolved_snapshot("agy");
        // No HOME is no proof.
        assert!(!super::inherits_home(&plain, &|_| None));
    }

    #[test]
    fn the_model_flag_is_read_for_the_measured_tools_only() {
        assert_eq!(
            model_flag_value("claude --model fable --effort xhigh", ToolKind::Claude).as_deref(),
            Some("fable")
        );
        assert_eq!(
            model_flag_value(
                "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
                ToolKind::Codex
            )
            .as_deref(),
            Some("gpt-5.6-sol")
        );
        assert_eq!(
            model_flag_value("codex --model=gpt-6-astra", ToolKind::Codex).as_deref(),
            Some("gpt-6-astra")
        );
        assert_eq!(model_flag_value("claude -m fable", ToolKind::Claude), None);
        assert_eq!(model_flag_value("grok -m grok-4.6", ToolKind::Grok), None);
        assert_eq!(
            model_flag_value("claude --effort xhigh", ToolKind::Claude),
            None
        );
        assert_eq!(
            model_flag_value("claude --model fable --model opus", ToolKind::Claude),
            None
        );
        assert_eq!(
            model_flag_value("claude --model --effort xhigh", ToolKind::Claude),
            None
        );
    }

    #[test]
    fn a_model_rewrite_replaces_only_the_value_and_keeps_every_other_word() {
        assert_eq!(
            replace_model_flag(
                "claude --permission-mode bypassPermissions --model fable --effort xhigh",
                ToolKind::Claude,
                "claude-opus-5"
            )
            .expect("a pinned claude command"),
            "claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh"
        );
        assert_eq!(
            replace_model_flag(
                "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
                ToolKind::Codex,
                "gpt-6-astra"
            )
            .expect("a pinned codex command"),
            "codex --yolo -m gpt-6-astra -c model_reasoning_effort=xhigh"
        );
        assert_eq!(
            replace_model_flag("codex --model=gpt-5.6-sol", ToolKind::Codex, "gpt-6-astra")
                .expect("a joined model flag"),
            "codex --model gpt-6-astra"
        );
        assert_eq!(
            replace_model_flag("claude --model fable", ToolKind::Claude, "a b")
                .expect("an unusual but bounded value"),
            "claude --model 'a b'"
        );
    }

    #[test]
    fn a_model_rewrite_refuses_what_it_cannot_do_safely() {
        for (cmd, tool) in [
            ("claude --effort xhigh", ToolKind::Claude),
            ("claude", ToolKind::Claude),
            ("claude --model a --model b", ToolKind::Claude),
            ("claude -m a", ToolKind::Claude),
            ("grok -m grok-4.6", ToolKind::Grok),
            ("claude --model a; rm -rf /", ToolKind::Claude),
        ] {
            assert!(replace_model_flag(cmd, tool, "x").is_err(), "{cmd:?}");
        }
        assert!(
            replace_model_flag("claude --model fable", ToolKind::Claude, "bad\nvalue").is_err()
        );
    }

    // --- the FOLLOW lookup -------------------------------------------------
    // Rows are named per case instead of edited out of one blob, so each case
    // states the whole inventory it is a claim about.
    const FABLEX: &str =
        "fablex = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"";
    const FABLE5: &str =
        "fable5 = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"";
    const OPUS5X: &str = "opus5x = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"";
    const OPUS5: &str = "opus5 = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"";
    const OPUS5H: &str = "opus5h = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort high\"";
    const OPUSBARE: &str =
        "opusbare = \"claude --permission-mode bypassPermissions --model opus --effort xhigh\"";
    const OPUSALT: &str =
        "opusalt = \"claude --permission-mode bypassPermissions --model opus-5 --effort xhigh\"";
    const OPUS55X: &str = "opus55x = \"claude --permission-mode bypassPermissions --model claude-opus-5-5 --effort xhigh\"";
    const OPUS55ALT: &str = "opus55alt = \"claude --permission-mode bypassPermissions --model opus-5-5 --effort xhigh\"";
    const WORK_FABLE: &str = "claude-work = \"cc-work --permission-mode bypassPermissions --model fable --effort xhigh\"";
    const WORK_OPUS: &str = "opus5x-work = \"cc-work --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"";
    const CLAUDE_SEAT: &str =
        "claude --permission-mode bypassPermissions --model fable --effort xhigh";

    fn inventory(rows: &[&str]) -> String {
        format!(
            "[clients]\nclaude = claude\ncc-work = claude config_home=/accounts/work\n\n[profiles]\n{}\n",
            rows.join("\n")
        )
    }

    fn follow(
        rows: &[&str],
        seat: &str,
        tool: ToolKind,
        observed: &str,
    ) -> Result<String, FollowRefusal> {
        let cfg = crate::config::parse_identity(&inventory(rows)).expect("config");
        followed_pin_in(&cfg, Some(Path::new("/h")), tool, seat, observed)
    }

    /// The seat command as a LAUNCH resolves it — through the same client
    /// expansion, so a test never encodes a quoting spelling of its own.
    fn resolved_seat(rows: &[&str], profile: &str) -> String {
        crate::config::parse_identity(&inventory(rows))
            .expect("config")
            .command(profile, Some(Path::new("/h")))
            .expect("resolution")
            .expect("profile")
            .as_str()
            .to_owned()
    }

    #[test]
    fn a_display_label_follows_the_configured_profile_whose_pin_it_satisfies() {
        // The operator's own inventory IS the display-label-to-flag-value table:
        // `claude-opus-5` is the spelling `Opus 5 (1M context)` satisfies, and
        // the 1M suffix is decoration on the label, not a pin of its own.
        let rows = [FABLEX, OPUS5X];
        for observed in ["Opus 5 (1M context)", "Opus 5"] {
            assert_eq!(
                follow(&rows, CLAUDE_SEAT, ToolKind::Claude, observed),
                Ok("claude-opus-5".to_owned()),
                "{observed:?}"
            );
        }
    }

    #[test]
    fn claude_56_switches_record_drift_and_follow_only_the_matching_version() {
        use crate::harness_state::current_identity;
        use crate::model_drift::{Decision, decide};

        let tool = ToolKind::Claude;
        let rows = [
            FABLEX,
            OPUS55X,
            r#"sonnet55x = "claude --permission-mode bypassPermissions --model claude-sonnet-5-5 --effort xhigh""#,
            r#"opus56x = "claude --permission-mode bypassPermissions --model claude-opus-5-6 --effort xhigh""#,
            r#"sonnet56x = "claude --permission-mode bypassPermissions --model claude-sonnet-5-6 --effort xhigh""#,
        ];
        // Only the labels and effort come from live Claude panes (2026-12-27).
        for (label, id) in [
            ("Opus 5.6", "claude-opus-5-6"),
            ("Sonnet 5.6", "claude-sonnet-5-6"),
        ] {
            let frame = format!(
                "────\n❯\n────\n  🧠 {label} (high)  📁 work\n  ⏵⏵ bypass permissions on\n"
            );
            let identity = current_identity(&frame, tool);
            assert_eq!(identity.effort.as_deref(), Some("high"));
            let Decision::Record { model, .. } =
                decide(&identity, Some("fable"), tool.adapter().pin_match)
            else {
                panic!("{label} must prove a switch from fable");
            };
            assert_eq!(model, label);
            assert_eq!(follow(&rows, CLAUDE_SEAT, tool, &model), Ok(id.to_owned()));
            assert_eq!(
                follow(&rows[..3], CLAUDE_SEAT, tool, &model),
                Err(FollowRefusal::NoCandidate)
            );
        }
    }

    #[test]
    fn an_opus_5_5_label_follows_its_own_version_and_never_opus_5() {
        // The context suffix normalizes away as it does for Opus 5, so each
        // label follows the pin of its own version beside the other's row.
        let rows = [FABLEX, OPUS5X, OPUS55X];
        for (observed, want) in [
            ("Opus 5.5 (1M context)", "claude-opus-5-5"),
            ("Opus 5.5", "claude-opus-5-5"),
            ("Opus 5 (1M context)", "claude-opus-5"),
        ] {
            assert_eq!(
                follow(&rows, CLAUDE_SEAT, ToolKind::Claude, observed),
                Ok(want.to_owned()),
                "{observed:?}"
            );
        }
        // No 5.5 row: the 5 pin is never borrowed.
        assert_eq!(
            follow(
                &[FABLEX, OPUS5X],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5.5 (1M context)"
            ),
            Err(FollowRefusal::NoCandidate)
        );
        // Two 5.5 spellings are refused rather than chosen.
        assert_eq!(
            follow(
                &[FABLEX, OPUS55X, OPUS55ALT],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5.5 (1M context)"
            ),
            Err(FollowRefusal::Ambiguous(vec![
                "claude-opus-5-5".to_owned(),
                "opus-5-5".to_owned()
            ]))
        );
    }

    #[test]
    fn the_tie_break_is_over_pin_values_and_prefers_the_versioned_one() {
        // Counted by LABEL the alias pairs read ambiguous; they carry ONE pin
        // value, so adding a byte-identical row cannot change the answer.
        assert_eq!(
            follow(
                &[FABLEX, FABLE5, OPUS5X, OPUS5],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5"
            ),
            follow(&[FABLEX, OPUS5X], CLAUDE_SEAT, ToolKind::Claude, "Opus 5"),
        );
        // Two DISTINCT values: the one naming a version is the more specific
        // answer, and two versioned spellings are refused rather than chosen.
        assert_eq!(
            follow(
                &[FABLEX, OPUSBARE, OPUS5X],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5"
            ),
            Ok("claude-opus-5".to_owned())
        );
        assert_eq!(
            follow(
                &[FABLEX, OPUS5X, OPUSALT],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5"
            ),
            Err(FollowRefusal::Ambiguous(vec![
                "claude-opus-5".to_owned(),
                "opus-5".to_owned()
            ]))
        );
    }

    #[test]
    fn a_candidate_must_differ_from_the_seat_in_the_model_value_alone() {
        // The ACCOUNT rule holds in BOTH directions — this is what keeps a
        // personal seat off a work profile and the work seat off a personal one,
        // so the conversation and the quota window cannot move. EFFORT is
        // the seat's own: a candidate's is ignored, and only its model value
        // is taken.
        assert_eq!(
            follow(
                &[FABLEX, WORK_OPUS],
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5"
            ),
            Err(FollowRefusal::NoCandidate),
            "a profile on another config home is never a candidate"
        );
        let rows = [FABLEX, WORK_FABLE, WORK_OPUS];
        let work_seat = resolved_seat(&rows, "claude-work");
        assert_eq!(
            follow(&rows, &work_seat, ToolKind::Claude, "Opus 5"),
            Ok("claude-opus-5".to_owned()),
            "the work seat follows the work profile"
        );
        assert_eq!(
            follow(&[FABLEX, OPUS5H], CLAUDE_SEAT, ToolKind::Claude, "Opus 5"),
            Ok("claude-opus-5".to_owned()),
            "the candidate's effort is ignored, never voted on"
        );
    }

    #[test]
    fn only_a_family_skeleton_asked_to_drop_the_account_loses_it() {
        let skeleton = |cmd: &str, account| super::family_skeleton(cmd, ToolKind::Claude, account);
        let words = |argv: &[&str]| {
            argv.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let home_a = "CLAUDE_CONFIG_DIR=/a claude --model opus --effort high";
        let home_b = "CLAUDE_CONFIG_DIR=/b claude --model=opus --effort high";
        // The follow's skeleton keeps the account, so it can never cross one.
        assert_ne!(
            skeleton(home_a, super::Account::Keep),
            skeleton(home_b, super::Account::Keep)
        );
        assert_eq!(
            super::model_skeleton(home_a, ToolKind::Claude),
            Some((
                words(&[
                    "CLAUDE_CONFIG_DIR=/a",
                    "claude",
                    "--model",
                    "--effort",
                    "high"
                ]),
                "opus".to_owned()
            ))
        );
        let family = Some((
            words(&["claude", "--model", "--effort", "high"]),
            Some("opus".to_owned()),
        ));
        assert_eq!(skeleton(home_a, super::Account::Drop), family);
        assert_eq!(
            skeleton(home_b, super::Account::Drop),
            family,
            "both flag forms"
        );
        // Drop removes the tool's own account variable and nothing else.
        assert_eq!(
            skeleton(&format!("OTHER=x {home_a}"), super::Account::Drop),
            Some((
                words(&["OTHER=x", "claude", "--model", "--effort", "high"]),
                Some("opus".to_owned())
            ))
        );
        assert_eq!(
            super::family_skeleton(
                "CODEX_HOME=/c codex -m gpt",
                ToolKind::Codex,
                super::Account::Drop
            ),
            Some((words(&["codex", "-m"]), Some("gpt".to_owned())))
        );
        // No model flag pins nothing under Drop and is no follow skeleton.
        let pinless = "CLAUDE_CONFIG_DIR=/a claude --effort high";
        assert_eq!(
            skeleton(pinless, super::Account::Drop),
            Some((words(&["claude", "--effort", "high"]), None))
        );
        assert_eq!(skeleton(pinless, super::Account::Keep), None);
        for unreadable in [
            "claude --model a --model b",
            "claude --effort high --model",
            "claude --model=",
            "claude 'x",
        ] {
            assert_eq!(
                skeleton(unreadable, super::Account::Drop),
                None,
                "{unreadable}"
            );
            assert_eq!(
                skeleton(unreadable, super::Account::Keep),
                None,
                "{unreadable}"
            );
        }
    }

    #[test]
    fn a_follow_refuses_loudly_for_everything_it_cannot_answer() {
        for (seat, tool, observed, want) in [
            (
                "claude --permission-mode bypassPermissions",
                ToolKind::Claude,
                "Opus 5",
                FollowRefusal::Pinless,
            ),
            (
                "claude --model a --model b",
                ToolKind::Claude,
                "Opus 5",
                FollowRefusal::Pinless,
            ),
            (
                "muse --provider meta --model muse-spark-1.3",
                ToolKind::Muse,
                "muse-spark-1.3",
                FollowRefusal::Unsupported,
            ),
            (
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Haiku 4.5",
                FollowRefusal::NoCandidate,
            ),
            (
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Fable 5.1",
                FollowRefusal::AlreadyPinned,
            ),
            (CLAUDE_SEAT, ToolKind::Claude, "", FollowRefusal::Unusable),
            (
                CLAUDE_SEAT,
                ToolKind::Claude,
                "Opus 5\u{1}",
                FollowRefusal::Unusable,
            ),
        ] {
            assert_eq!(
                follow(&[FABLEX, OPUS5X], seat, tool, observed),
                Err(want),
                "{seat:?} / {observed:?}"
            );
        }
        // The label cap is a BOUNDARY, so it is pinned as one: a row on one side
        // only cannot tell `>` from `>=`.
        for (len, want) in [
            (super::FOLLOW_LABEL_MAX, FollowRefusal::NoCandidate),
            (super::FOLLOW_LABEL_MAX + 1, FollowRefusal::Unusable),
        ] {
            let observed = "m".repeat(len);
            assert_eq!(
                follow(&[FABLEX, OPUS5X], CLAUDE_SEAT, ToolKind::Claude, &observed),
                Err(want),
                "a label of {len} bytes against a cap of {}",
                super::FOLLOW_LABEL_MAX
            );
        }
    }

    #[test]
    fn only_the_named_flag_pairs_after_the_binary_are_split_out() {
        for (cmd, flags, head, moved) in [
            (
                "codex -m m -c a=1 -c 'b=\"x  y\"'",
                &["-c"][..],
                "codex -m m",
                "-c a=1 -c 'b=\"x  y\"'",
            ),
            (
                "codex --config=a=1 -m m",
                &["-c", "--config"],
                "codex -m m",
                "--config=a=1",
            ),
            ("codex -m m -c", &["-c"], "codex -m m -c", ""),
            ("codex x -- -c a=1", &["-c"], "codex x -- -c a=1", ""),
            ("env A=1 codex -c a=1", &["-c"], "env A=1 codex", "-c a=1"),
            ("FOO=1 codex -c a=1", &["-c"], "FOO=1 codex", "-c a=1"),
            ("codex -c a=1", &[], "codex -c a=1", ""),
            ("codex -c 'a=1", &["-c"], "codex -c 'a=1", ""),
        ] {
            assert_eq!(
                super::split_flag_pairs(cmd, flags),
                (head.to_owned(), moved.to_owned()),
                "{cmd}"
            );
        }
    }

    /// The operands are the quote-resolved words AFTER the harness word, never
    /// the harness word or its prefix; only a command led by its harness runs
    /// it first.
    #[test]
    fn the_operands_are_the_resolved_words_after_the_harness_word() {
        for (cmd, first, operands) in [
            (
                "codex -m 'gpt 6' -p\"w x\"",
                true,
                &["-m", "gpt 6", "-pw x"][..],
            ),
            ("CODEX_HOME=/a codex --oss", true, &["--oss"][..]),
            ("env A=1 codex -p work", false, &["-p", "work"][..]),
            ("/opt/bin/claude", true, &[][..]),
        ] {
            let parsed = lex_simple_command(cmd).unwrap();
            assert_eq!(
                (parsed.runs_first(), parsed.operands()),
                (
                    first,
                    operands
                        .iter()
                        .map(|word| (*word).to_owned())
                        .collect::<Vec<_>>()
                        .as_slice()
                ),
                "{cmd}"
            );
        }
    }
}
