//! Translate a literal subset of presets, or carry the complete generated argument vector.

use std::cell::Cell;

use super::{EFFORT_ENV, Seat, request};
use crate::tool::{EffortSpec, ToolKind};
use crate::{launch_cmd, words};

/// Standard output contract. The caller checks status and interprets the response.
pub enum Output {
    /// Claude print result object.
    ClaudeJson,
    /// Codex final text.
    LastMessage,
}

/// An unattended invocation with a prompt on standard input.
pub struct HeadlessPlan {
    /// Executable, without arguments.
    pub program: String,
    /// Literal arguments after the executable.
    pub args: Vec<String>,
    /// Child assignments, applied last.
    pub env: Vec<(String, String)>,
    /// Inherited effort overrides to remove first.
    pub unset_env: &'static [&'static str],
    /// What to read from standard output.
    pub output: Output,
}

pub(super) fn plan(seat: &Seat) -> Result<HeadlessPlan, String> {
    let output = match seat.tool {
        ToolKind::Claude => Output::ClaudeJson,
        ToolKind::Codex => Output::LastMessage,
        tool => {
            return Err(format!(
                "no unattended adapter for harness {}",
                tool.as_str()
            ));
        }
    };
    let line = seat.command.as_str();
    let parsed = launch_cmd::lex_simple_command(line).map_err(|_| "expected a simple command")?;
    if !parsed.runs_first() {
        return Err("unsupported env prefix in unattended profile".into());
    }
    let literal = literal_words(line)?;
    let mut env = Vec::new();
    let mut args = Vec::new();
    let mut program = None;
    for word in literal {
        if program.is_some() {
            args.push(word.value);
        } else if word.assignment {
            let (key, value) = word
                .value
                .split_once('=')
                .ok_or("invalid child assignment")?;
            assignment(seat, key, value, &env)?;
            env.push((key.to_owned(), value.to_owned()));
        } else {
            program = Some(word.value);
        }
    }
    let program = program.ok_or("missing program")?;
    if launch_cmd::launch_binary(&parsed).word != program || args != parsed.operands() {
        return Err("unstable unattended command words".into());
    }
    if seat.account.is_some()
        && !env
            .iter()
            .any(|(key, _)| Some(key.as_str()) == seat.tool.adapter().config_home_env)
    {
        return Err("missing client account assignment".into());
    }
    if !seat.is_composed() {
        check_preset(seat, &args)?;
    }
    match output {
        Output::ClaudeJson => {
            if seat.limits.as_ref().is_some_and(|limits| limits.skill_off) {
                args.push("--disable-slash-commands".into());
            }
            args.extend(
                [
                    "--print",
                    "--output-format",
                    "json",
                    "--no-session-persistence",
                ]
                .map(String::from),
            );
        }
        Output::LastMessage => {
            args.insert(0, "exec".into());
            args.extend(["--ephemeral", "--skip-git-repo-check", "-"].map(String::from));
        }
    }
    Ok(HeadlessPlan {
        program,
        args,
        env,
        unset_env: seat.unset_env(),
        output,
    })
}

pub(super) fn literal_words(line: &str) -> Result<Vec<words::Word>, String> {
    let expanded = Cell::new(false);
    let literal = words::split_words(line, &|_| {
        expanded.set(true);
        None
    })
    .map_err(|_| "invalid command words")?;
    if expanded.get() {
        return Err("unattended commands require literal words. Remove $ and ~ expansions".into());
    }
    if line.contains('\0') {
        return Err("expected literal seat words".into());
    }
    Ok(literal)
}

fn assignment(seat: &Seat, key: &str, value: &str, env: &[(String, String)]) -> Result<(), String> {
    if env.iter().any(|(name, _)| name == key) {
        return Err(format!("duplicate unattended assignment {key}"));
    }
    if Some(key) == seat.tool.adapter().config_home_env
        && seat.account.as_ref().and_then(|path| path.to_str()) == Some(value)
    {
        return Ok(());
    }
    if seat.limits.as_ref().is_some_and(|limits| limits.mcp_off)
        && matches!(
            (key, value),
            ("ENABLE_CLAUDEAI_MCP_SERVERS", "false") | ("CLAUDE_CODE_DISABLE_ARTIFACT", "1")
        )
    {
        return Ok(());
    }
    if key == EFFORT_ENV && seat.tool == ToolKind::Claude {
        if seat.effort() == Some(value) {
            return Ok(());
        }
        return Err("invalid CLAUDE_CODE_EFFORT_LEVEL".into());
    }
    Err(format!("unsupported unattended profile assignment {key}"))
}

// Allow only options with one scalar value. Any unknown option could consume a
// prompt, change the output grammar, or carry a restriction that exec would lose.
fn check_preset(seat: &Seat, args: &[String]) -> Result<(), String> {
    let mut tail = args.iter();
    while let Some(flag) = tail.next() {
        match (seat.tool, flag.as_str()) {
            (ToolKind::Claude | ToolKind::Codex, "--model") | (ToolKind::Codex, "-m") => {
                let model = tail.next().ok_or_else(|| format!("missing {flag} value"))?;
                if !request::model_token(model) || seat.model() != Some(model.as_str()) {
                    return Err(format!("expected one literal {flag} value"));
                }
            }
            (ToolKind::Claude, "--effort") | (ToolKind::Codex, "-c" | "--config") => {
                let value = tail.next().ok_or_else(|| format!("missing {flag} value"))?;
                let requested = match seat.tool.adapter().effort {
                    EffortSpec::Flag { .. } => Some(value.as_str()),
                    EffortSpec::ConfigPair { key, .. } => {
                        value.strip_prefix(key).and_then(|s| s.strip_prefix('='))
                    }
                    EffortSpec::Unsupported => None,
                };
                if requested.is_none() || requested != seat.effort() || seat.assigns_effort {
                    return Err(format!("invalid {flag} effort or conflicting {EFFORT_ENV}"));
                }
            }
            (_, "-p") => return Err("conflicting -p or --output-format".into()),
            _ => return Err(refusal(flag)),
        }
    }
    Ok(())
}

// Only an option name can enter a diagnostic. A short option can carry its
// argument in the same word. A positional word can be the entire prompt.
fn refusal(word: &str) -> String {
    if word == "resume" {
        return "unsupported unattended subcommand resume".into();
    }
    let name = word.split_once('=').map_or(word, |(key, _)| key);
    if let Some(long) = name.strip_prefix("--") {
        if long.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && long
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return format!("unattended run cannot preserve {name}");
        }
    } else if let Some(short) = name
        .strip_prefix('-')
        .and_then(|rest| rest.as_bytes().first())
        && short.is_ascii_alphabetic()
    {
        return format!("unattended run cannot preserve -{}", char::from(*short));
    }
    "unsupported prompt or subcommand in unattended profile".into()
}
