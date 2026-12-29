//! The launch contract for a slim worker. Only spawn checks the
//! feature switch. Every subsequent start trusts the row and rechecks its inputs.

use crate::json::Value;
use crate::launch_cmd::{Resolved, SimpleCommand};
use crate::meta::{Slim, SlimSeat};
use crate::store::SourceRead;
use crate::tool::SlimSpec;
use std::path::Path;
use tools::Tools;
pub(super) use tools::exercise_record;

mod codex;
mod tools;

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

/// For automatic selection only the profile and incompatible layers count.
pub(crate) fn check_destination(
    command: &SimpleCommand,
    seat: &SlimSeat,
    home: Option<&Path>,
    cwd: &Path,
) -> Result<(), String> {
    check(command)?;
    if command.tool().adapter().launch.slim == SlimSpec::Codex {
        codex::overrides(
            command.operands(),
            home,
            cwd.into(),
            seat,
            &mut Tools::default(),
        )?;
    }
    Ok(())
}

pub(crate) enum Destination<'a> {
    Existing(&'a Path),
    Checkout {
        path: &'a Path,
        main: &'a Path,
        commit: &'a str,
    },
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for Destination<'a> {
    fn from(path: &'a P) -> Self {
        Self::Existing(path.as_ref())
    }
}

pub(crate) fn admit<'a>(
    command: &SimpleCommand,
    seat: &SlimSeat,
    store: Option<&super::composed::Account>,
    cwd: impl Into<Destination<'a>>,
    base: Option<&Path>,
    remedy: &str,
) -> Result<(), String> {
    check(command)?;
    let account = store.ok_or("--slim needs an absolute account path")?;
    let explicit = account.base.is_none().then_some(account.path.as_path());
    let home = account.base.as_deref().map(Path::new).or(base);
    let known = resolve(command, seat, &account.path, home, explicit, cwd.into())?;
    known.require(seat, explicit).map_err(|why| why + remedy)
}

fn resolve(
    command: &SimpleCommand,
    seat: &SlimSeat,
    account: &Path,
    base: Option<&Path>,
    explicit: Option<&Path>,
    cwd: Destination<'_>,
) -> Result<Tools, String> {
    let mut known = Tools::default();
    match command.tool().adapter().launch.slim {
        SlimSpec::Claude => {
            let home = base.ok_or("--slim needs an absolute HOME for Claude")?;
            known.claude(seat, account, explicit, home);
        }
        SlimSpec::Codex => {
            let words = codex::overrides(command.operands(), Some(account), cwd, seat, &mut known)?;
            known.words = words;
            if !seat.skill.is_empty() {
                known.codex_skills(account, base);
            }
        }
        SlimSpec::None => return Err("--slim needs Claude or Codex".into()),
    }
    Ok(known)
}

pub(crate) fn account_path(account: &Resolved) -> Option<&std::path::Path> {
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

/// Launch flags and instruction lines must use the same read of the account.
#[derive(Default)]
pub(super) struct Start {
    pub(super) words: String,
    pub(super) text: String,
    pub(super) missing: Vec<String>,
}

pub(super) fn start(
    seat: &super::Seat,
    identity: &super::ConfigHomeIdentity,
) -> Result<Start, String> {
    let Some(claim) = &seat.slim else {
        return Ok(Start::default());
    };
    let account =
        account_path(&identity.effective).ok_or("--slim needs an absolute account path")?;
    let base = match &identity.recorded_base {
        crate::meta::RecordedConfigHomeBase::Path(home) => Some(home.as_path()),
        _ => account_path(&identity.current_base),
    };
    let explicit =
        matches!(identity.recorded, crate::meta::RecordedConfigHome::Path(_)).then_some(account);
    let command = crate::launch_cmd::lex_simple_command(seat.command.as_str())
        .map_err(|why| why.to_string())?;
    let known = resolve(
        &command,
        claim,
        account,
        base,
        explicit,
        Destination::Existing(Path::new(&seat.work_dir)),
    )?;
    let (text, missing) = known.describe(claim);
    let words = match seat.tool.adapter().launch.slim {
        SlimSpec::Claude => claude(claim, &identity.effective, base, &known)?,
        SlimSpec::Codex => known.words,
        SlimSpec::None => return Err("--slim needs Claude or Codex".into()),
    };
    Ok(Start {
        words,
        text,
        missing,
    })
}

/// Append to the current command so an effort replay since account selection survives.
pub(super) fn apply(seat: &mut super::Seat, words: &str) {
    if !words.is_empty() {
        let command = format!("{}{words}", seat.command.as_str());
        seat.command = seat.command.with_text(command);
    }
}

fn claude(
    seat: &SlimSeat,
    account: &Resolved,
    base: Option<&Path>,
    known: &Tools,
) -> Result<String, String> {
    let mut fields = settings(seat.form, account, base)?;
    let config = known.mcp_config(seat, &mut fields)?;
    let quoted = crate::words::shell_quote(&Value::Obj(fields).render());
    Ok(format!(
        " --no-chrome --strict-mcp-config --mcp-config {config} \
         --tools Bash,Read,Edit,Write,Monitor,TaskStop,WebSearch,WebFetch,ToolSearch \
         --settings {quoted} --system-prompt-snapshot off"
    ))
}

fn settings(
    form: Slim,
    account: &Resolved,
    base: Option<&Path>,
) -> Result<Vec<(String, Value)>, String> {
    let (Resolved::Path(account), Some(home)) = (account, base) else {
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
    Ok(vec![
        ("autoMemoryEnabled".to_owned(), Value::Bool(false)),
        ("enableArtifact".to_owned(), Value::Bool(false)),
        ("claudeMdExcludes".to_owned(), Value::Arr(files)),
    ])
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
            assert!(settings(Slim::On, &missing, super::account_path(&home)).is_err());
            assert!(settings(Slim::On, &home, super::account_path(&missing)).is_err());
        }
    }
}
