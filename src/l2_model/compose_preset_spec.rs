//! Acceptance of the permission options that a configured profile names for an unattended run.
//!
//! A job has exactly the options of its profile: ae adds none, drops none and changes none. The
//! reference is a profile that names none, and its job stands here in literal words from the
//! contract. Every profile, account and path is invented, and no client starts.

use std::fs;
use std::path::PathBuf;

use crate::compose::{self, HeadlessPlan, Output, Seat};

/// Composed seats are off, because a profile needs no switch. Each client has a separate account.
const GLOBAL: &str = "[features]\ncompose = off\n\n[clients]\n\
                      cc-lab = claude config_home=\"/srv/shared accounts/claude lab\"\n\
                      cx-lab = codex config_home=\"/srv/shared accounts/codex lab\"\n\n\
                      [profiles]\n";
const CLAUDE_STORE: (&str, &str) = ("CLAUDE_CONFIG_DIR", "/srv/shared accounts/claude lab");
const CODEX_STORE: (&str, &str) = ("CODEX_HOME", "/srv/shared accounts/codex lab");

/// The shipped forms. `@` is the place of the permission option.
const CLAUDE: &str = "claude @ --model claude-opus-5-6 --effort high";
const CLAUDE_LAB: &str = "cc-lab --model claude-opus-5-6 --effort high @";
const CODEX: &str = "codex @ -m gpt-6.2-sol -c model_reasoning_effort=high";
const CODEX_LAB: &str = "cx-lab -m gpt-6.2-sol -c model_reasoning_effort=high @";

/// The arguments of a job whose profile names no permission option.
const CLAUDE_JOB: &str =
    "--model claude-opus-5-6 --effort high --print --output-format json --no-session-persistence";
const CODEX_JOB: &str =
    "exec -m gpt-6.2-sol -c model_reasoning_effort=high --ephemeral --skip-git-repo-check -";

/// A private folder that the test creates itself, because it also removes it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("ae-preset-{}", std::process::id()));
        let mut names = (0..1000).map(|attempt| base.with_extension(attempt.to_string()));
        let made = names.find(|root| fs::create_dir(root).is_ok());
        Self(made.unwrap_or_else(|| panic!("no free folder at {}", base.display())))
    }

    /// The seat of a global profile that runs `command`.
    fn seat(&self, command: &str) -> Seat {
        let global = self.0.join("config");
        fs::write(&global, format!("{GLOBAL}preset = {command}\n"))
            .unwrap_or_else(|why| panic!("{}: {why}", global.display()));
        compose::resolve("preset", &global, Some(&self.0))
            .unwrap_or_else(|why| panic!("`{command}` must resolve: {why}"))
    }

    fn job(&self, command: &str) -> HeadlessPlan {
        let seat = self.seat(command);
        seat.headless()
            .unwrap_or_else(|why| panic!("`{command}` must run unattended: {why}"))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_job_has_exactly_the_permission_options_that_its_profile_names() {
    let folder = Folder::new();

    // The plain control: no option in the profile, no permission in the job.
    for (form, args, account) in [
        (CLAUDE, CLAUDE_JOB, None),
        (CLAUDE_LAB, CLAUDE_JOB, Some(CLAUDE_STORE)),
        (CODEX, CODEX_JOB, None),
        (CODEX_LAB, CODEX_JOB, Some(CODEX_STORE)),
    ] {
        let silent = folder.job(&form.replace('@', ""));
        assert_eq!(silent.args, args.split(' ').collect::<Vec<_>>(), "`{form}`");
        let env: Vec<_> = account
            .into_iter()
            .map(|(name, path)| (name.to_owned(), path.to_owned()))
            .collect();
        assert_eq!(silent.env, env, "`{form}`");
    }

    // What a run cannot keep as written is refused, never dropped, completed or widened.
    for (form, written) in [
        (CODEX, "-a untrusted"),
        (CODEX, "-a invented"),
        (CODEX, "-a never -a untrusted"),
        (CODEX, "-a --yolo"),
        (CODEX_LAB, "-a"),
        (CODEX, "--yolo --yolo"),
        (CODEX, "--yolo --sandbox read-only"),
        (CODEX, "--permission-mode plan"),
        (CLAUDE, "--yolo"),
        (CLAUDE, "-a never"),
        (CLAUDE, "--permission-mode invented"),
        (CLAUDE, "--permission-mode --dangerously-skip-permissions"),
        (CLAUDE_LAB, "--permission-mode"),
        (CLAUDE, "--permission-mode plan --permission-mode auto"),
        (
            CLAUDE,
            "--permission-mode plan --dangerously-skip-permissions",
        ),
    ] {
        let why = match folder.seat(&form.replace('@', written)).headless() {
            Ok(plan) => panic!("`{written}` must not run: {:?}", plan.args),
            Err(why) => why,
        };
        // The cause is a whole word, because `-a` is also a part of other words.
        let told: Vec<&str> = why
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .collect();
        let mut options = written.split(' ').filter(|word| word.starts_with('-'));
        assert!(options.any(|word| told.contains(&word)), "{written}: {why}");
        assert!(!why.contains("invented"), "a value in the refusal: {why}");
    }

    // The named option arrives once and whole, before the option in the last column.
    for (form, written, before) in [
        (CLAUDE, "--permission-mode bypassPermissions", "--model"),
        (CLAUDE_LAB, "--permission-mode plan", "--print"),
        (CODEX, "--yolo", "-"),
        (CODEX_LAB, "-a never", "-"),
    ] {
        let command = form.replace('@', written);
        let pane = folder.seat(&command);
        assert!(pane.interactive().as_str().contains(written), "{command}");
        let silent = folder.job(&form.replace('@', ""));
        let mut plan = folder.job(&command);
        // `exec` rejects `-a` and takes the same setting under its own name.
        let wanted = written.replace("-a never", "-c approval_policy=never");
        let cells: Vec<&str> = wanted.split(' ').collect();
        let at = plan.args.windows(cells.len()).position(|run| run == cells);
        let at = at.unwrap_or_else(|| panic!("`{command}` needs {cells:?}: {:?}", plan.args));
        // The Claude pair keeps its place. For Codex, any option after `exec` may follow.
        let next = silent.args.get(at).map_or("", String::as_str);
        assert!(next.starts_with(before), "`{command}`: {:?}", plan.args);
        plan.args.drain(at..at + cells.len());
        let rest = |plan: HeadlessPlan| {
            let last = matches!(plan.output, Output::LastMessage);
            (plan.program, plan.args, plan.env, plan.unset_env, last)
        };
        assert_eq!(rest(plan), rest(silent), "`{command}` changes nothing else");
    }
}
