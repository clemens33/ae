//! The launch contract for a slim worker. Only spawn checks the
//! feature switch. Every subsequent start trusts the row and rechecks its inputs.

use crate::json::Value;
use crate::launch_cmd::{Resolved, SimpleCommand};
use crate::meta::Slim;
use crate::store::SourceRead;
use crate::tool::SlimSpec;

mod codex;

pub(crate) fn rules() -> Result<String, String> {
    let root = crate::doors::state_root(crate::shape::current())
        .ok_or_else(|| "cannot locate slim-rules.md without a state root".to_owned())?;
    let path = root.join("slim-rules.md");
    let refusal = || {
        format!(
            "--slim needs {} to be a regular file with 1–4096 bytes of nonblank UTF-8 text and no NUL",
            path.display()
        )
    };
    let Ok(SourceRead::Ready(bytes)) = crate::store::read_nofollow_capped(&path, 4096) else {
        return Err(refusal());
    };
    let text = String::from_utf8(bytes).map_err(|_| refusal())?;
    if text.contains('\0') || text.trim().is_empty() {
        return Err(refusal());
    }
    Ok(text)
}

pub(crate) fn check(command: &SimpleCommand) -> Result<(), String> {
    match command.tool().adapter().launch.slim {
        SlimSpec::Claude => check_claude(command),
        SlimSpec::Codex => crate::codex_config::slim::check(command.operands()),
        SlimSpec::None => {
            Err("--slim needs Claude or Codex. Use reseat with --no-slim to change clients.".into())
        }
    }
}

fn check_claude(command: &SimpleCommand) -> Result<(), String> {
    for word in command.operands() {
        let flag = word.split('=').next().unwrap_or_default();
        if matches!(
            flag,
            "--settings"
                | "--tools"
                | "--mcp-config"
                | "--strict-mcp-config"
                | "--setting-sources"
                | "--safe-mode"
                | "--append-system-prompt"
                | "--append-system-prompt-file"
                | "--system-prompt-snapshot"
                | "--chrome"
                | "--no-chrome"
                | "--"
        ) {
            return Err(format!(
                "--slim conflicts with {flag} in the profile. Remove it or use --no-slim on reseat."
            ));
        }
    }
    Ok(())
}

/// Only what varies by destination. Automatic selection skips incompatible
/// profiles but leaves errors in the owner's shared rules to admission.
pub(crate) fn check_destination(
    command: &SimpleCommand,
    form: Slim,
    home: Option<&std::path::Path>,
    cwd: &std::path::Path,
) -> Result<(), String> {
    check(command)?;
    if command.tool().adapter().launch.slim == SlimSpec::Codex {
        codex::overrides(command.operands(), home, cwd, form)?;
    }
    Ok(())
}

pub(super) fn account_path(account: &Resolved) -> Option<&std::path::Path> {
    match account {
        Resolved::Path(home) => Some(home),
        _ => None,
    }
}

#[cfg(test)]
fn check_profile(command: &str) -> Result<(), String> {
    let parsed = crate::launch_cmd::lex_simple_command(command).map_err(|why| why.to_string())?;
    check(&parsed)
}

pub(super) fn apply(
    seat: &mut super::Seat,
    account: &Resolved,
    base: &Resolved,
) -> Result<(), String> {
    let Some(form) = seat.slim else { return Ok(()) };
    let command = match seat.tool.adapter().launch.slim {
        SlimSpec::Claude => claude(seat.command.as_str(), form, account, base)?,
        SlimSpec::Codex => {
            let parsed = crate::launch_cmd::lex_simple_command(seat.command.as_str())
                .map_err(|why| why.to_string())?;
            let words = codex::overrides(
                parsed.operands(),
                account_path(account),
                std::path::Path::new(&seat.work_dir),
                form,
            )?;
            format!("{}{words}", seat.command.as_str())
        }
        SlimSpec::None => return Err("--slim needs Claude or Codex".into()),
    };
    seat.command = seat.command.with_text(command);
    Ok(())
}

fn claude(
    profile: &str,
    form: Slim,
    account: &Resolved,
    base: &Resolved,
) -> Result<String, String> {
    let quoted = crate::words::shell_quote(&settings(form, account, base)?);
    Ok(format!(
        "{profile} --no-chrome --strict-mcp-config --mcp-config '{{\"mcpServers\":{{}}}}' \
         --tools Bash,Read,Edit,Write,Monitor,TaskStop,WebSearch,WebFetch,ToolSearch \
         --settings {quoted} --system-prompt-snapshot off"
    ))
}

fn settings(form: Slim, account: &Resolved, base: &Resolved) -> Result<String, String> {
    let (Resolved::Path(account), Resolved::Path(home)) = (account, base) else {
        return Err("--slim needs absolute paths for HOME and the Claude account".into());
    };
    let mut files = Vec::new();
    for dir in [account, &home.join(".claude")] {
        for name in ["CLAUDE.md", "rules/**"] {
            let path = dir.join(name);
            let name = path
                .to_str()
                .ok_or_else(|| "--slim needs UTF-8 account paths".to_owned())?;
            if !files
                .iter()
                .any(|entry: &Value| entry.as_str() == Some(name))
            {
                files.push(Value::str(name));
            }
        }
    }
    if form == Slim::Bare {
        files.extend(
            [
                "**/CLAUDE.md",
                "**/CLAUDE.local.md",
                "**/AGENTS.md",
                "**/.claude/rules/**",
            ]
            .map(Value::str),
        );
    }
    Ok(Value::Obj(vec![
        ("autoMemoryEnabled".to_owned(), Value::Bool(false)),
        ("enableArtifact".to_owned(), Value::Bool(false)),
        ("claudeMdExcludes".to_owned(), Value::Arr(files)),
    ])
    .render())
}

#[cfg(test)]
mod tests {
    use super::{Resolved, Slim, check_profile, settings};

    #[test]
    fn slim_owns_both_browser_flags_and_needs_to_append_options() {
        for flag in ["--chrome", "--no-chrome", "--"] {
            let why = check_profile(&format!("claude {flag}")).expect_err("reserved word");
            assert!(why.contains(flag), "{why}");
        }
        assert!(check_profile("claude --model opus").is_ok());
    }

    #[test]
    fn both_known_roots_are_needed_to_exclude_global_rules() {
        let home = Resolved::Path("/home/test".into());
        for missing in [Resolved::Absent, Resolved::Unknown("relative".into())] {
            assert!(settings(Slim::On, &missing, &home).is_err());
            assert!(settings(Slim::On, &home, &missing).is_err());
        }
    }
}
