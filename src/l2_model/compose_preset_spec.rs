//! Acceptance of the permission options that a configured profile names for an unattended run.
//!
//! A job has exactly the options of its profile: ae adds none, drops none and changes none. The
//! reference is a profile that names none, and its job stands here in literal words from the
//! contract. Every profile, account and path is invented, and no client starts.
//!
//! Grok and Antigravity follow the rulings of 28 December 2026 for the slice with four providers:
//! the profile keeps its options in order, and ae adds one fixed tail behind them.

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

/// What ae adds behind the options of the profile, as measured with grok 1.0.116 and agy 1.6.4.
/// The `-p` of Grok takes an optional value, so no word may follow it. Antigravity reads the
/// prompt from standard input only without a `-p`, and `--no-server` keeps the job out of a
/// server that other windows share.
const GROK_TAIL: &str = "--output-format plain -p";
const AGY_TAIL: &str = "--no-server --disable-slash-commands --output-format text";

/// A second executable of both clients, each approved for a profile of the same harness.
const PAIRS: &str = "[clients]\ngk-lab = '/opt/ai tools/grok'\nag-lab = '/opt/ai tools/agy'\n\n\
                     [profiles]\ngrok-high = grok -m grok-4.7 --effort high\n\
                     agy-medium = agy --model gemini-helium-medium\n\n\
                     [client_pairs]\ngrok-high = gk-lab\nagy-medium = ag-lab\n";
/// Composed seats are on, and every client runs on its default account.
const COMPOSING: &str = "[features]\ncompose = on\n\n\
                         [clients]\ncc-bare = claude\ncx-bare = codex\n\
                         gk-bare = grok\nag-bare = agy\n\n\
                         [profiles]\ngrok-high = gk-bare -m grok-4.7 --effort high\n";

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

    /// Why the profile that runs `command` gets no job.
    fn refusal(&self, command: &str) -> String {
        match self.seat(command).headless() {
            Ok(plan) => panic!("`{command}` must not run: {:?}", plan.args),
            Err(why) => why,
        }
    }

    /// `word` under the global config `text`.
    fn resolve(&self, text: &str, word: &str) -> Result<Seat, String> {
        let global = self.0.join("config");
        fs::write(&global, text).unwrap_or_else(|why| panic!("{}: {why}", global.display()));
        compose::resolve(word, &global, Some(&self.0))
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

#[test]
fn a_grok_or_antigravity_job_is_its_profile_and_a_fixed_tail() {
    let folder = Folder::new();
    for (command, tail) in [
        ("grok", GROK_TAIL),
        ("grok --always-approve -m grok-4.7 --effort high", GROK_TAIL),
        (
            "grok --model grok-4.7 --reasoning-effort low --permission-mode plan --sandbox strict",
            GROK_TAIL,
        ),
        // Another order is another job, and the bare switch may be the last option.
        (
            "grok --sandbox strict --permission-mode dontAsk -m grok-4.7 --always-approve",
            GROK_TAIL,
        ),
        ("agy", AGY_TAIL),
        (
            "agy --dangerously-skip-permissions --model gemini-helium-medium",
            AGY_TAIL,
        ),
        // The sandbox of Antigravity takes no value: the word behind it is the next option.
        (
            "agy --sandbox --mode plan --effort high --model gemini-helium-medium",
            AGY_TAIL,
        ),
        (
            "agy --model gemini-helium-medium --mode accept-edits --dangerously-skip-permissions --sandbox",
            AGY_TAIL,
        ),
    ] {
        let mut words = command.split(' ');
        let program = words.next().unwrap_or_default();
        let wanted: Vec<&str> = words.chain(tail.split(' ')).collect();
        let plan = folder.job(command);
        assert_eq!(plan.program, program, "`{command}`");
        assert_eq!(plan.args, wanted, "`{command}`");
        assert!(plan.env.is_empty(), "`{command}`: {:?}", plan.env);
        assert!(plan.unset_env.is_empty(), "`{command}`");
        let json = matches!(plan.output, Output::ClaudeJson);
        assert!(!json, "`{command}` answers in plain text");
    }
}

#[test]
fn an_approved_pair_of_grok_or_antigravity_runs_the_other_executable() {
    let folder = Folder::new();
    for (word, client, program, options, tail) in [
        (
            "grok-high@gk-lab",
            "gk-lab",
            "/opt/ai tools/grok",
            "-m grok-4.7 --effort high",
            GROK_TAIL,
        ),
        (
            "agy-medium@ag-lab",
            "ag-lab",
            "/opt/ai tools/agy",
            "--model gemini-helium-medium",
            AGY_TAIL,
        ),
    ] {
        let seat = folder
            .resolve(PAIRS, word)
            .unwrap_or_else(|why| panic!("`{word}` must resolve: {why}"));
        assert_eq!(seat.client(), Some(client), "`{word}`");
        let plan = seat
            .headless()
            .unwrap_or_else(|why| panic!("`{word}` must run unattended: {why}"));
        assert_eq!(plan.program, program, "`{word}`");
        let wanted: Vec<&str> = options.split(' ').chain(tail.split(' ')).collect();
        assert_eq!(plan.args, wanted, "`{word}`");
        assert!(plan.env.is_empty(), "`{word}`: {:?}", plan.env);
    }
}

/// Every value here is the word `invented`, so that no refusal can repeat one unseen.
#[test]
fn what_grok_or_antigravity_cannot_keep_is_refused_by_name() {
    const GROK: &str = "grok -m grok-4.7";
    const AGY: &str = "agy --model gemini-helium-medium";
    let folder = Folder::new();
    let says = |why: &str, option: &str| {
        why.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|word| word == option)
    };
    for (base, written) in [
        (GROK, "--no-memory"),
        (GROK, "--continue"),
        (GROK, "-c"),
        (GROK, "--rules invented"),
        (GROK, "--prompt-file invented"),
        (GROK, "--output-format json"),
        (GROK, "--single invented"),
        (GROK, "-p"),
        (AGY, "--continue"),
        (AGY, "--add-dir invented"),
        (AGY, "--output-format json"),
        (AGY, "--server"),
        (AGY, "--no-server"),
        (AGY, "--print"),
        (AGY, "-p invented"),
        (AGY, "-i invented"),
        // Without its value, an option would take the first word of the tail.
        ("grok --always-approve", "-m"),
        (GROK, "--effort"),
        (GROK, "--reasoning-effort"),
        (GROK, "--permission-mode"),
        (GROK, "--sandbox"),
        ("agy --dangerously-skip-permissions", "--model"),
        (AGY, "--effort"),
        (AGY, "--mode"),
        // Another option is no value.
        (GROK, "--permission-mode --always-approve"),
        (AGY, "--mode --sandbox"),
    ] {
        let why = folder.refusal(&format!("{base} {written}"));
        let mut options = written.split(' ').filter(|word| word.starts_with('-'));
        let named = options.any(|option| says(&why, option));
        assert!(named, "`{base} {written}`: {why}");
        assert!(!why.contains("invented"), "a value in the refusal: {why}");
    }
    for (command, variable) in [
        ("XAI_API_KEY=invented grok -m grok-4.7", "XAI_API_KEY"),
        ("GEMINI_API_KEY=invented agy", "GEMINI_API_KEY"),
    ] {
        let why = folder.refusal(command);
        assert!(says(&why, variable), "`{command}`: {why}");
        assert!(!why.contains("invented"), "a value in the refusal: {why}");
    }
    // A word behind a switch is a prompt, and a prompt never comes from a profile.
    for command in [
        "grok -m grok-4.7 invented",
        "grok --always-approve invented -m grok-4.7",
        "agy --model gemini-helium-medium invented",
        "agy --sandbox invented --model gemini-helium-medium",
        "agy --dangerously-skip-permissions invented",
    ] {
        let why = folder.refusal(command);
        assert!(!why.contains("invented"), "a prompt in the refusal: {why}");
    }
}

#[test]
fn a_composed_word_for_grok_or_antigravity_points_to_a_profile() {
    let folder = Folder::new();
    // The controls: the same file composes both other clients and holds a profile of Grok.
    for word in [
        "cc-bare:claude-opus-5-6",
        "cx-bare:gpt-6.2-sol",
        "grok-high",
    ] {
        let found = folder.resolve(COMPOSING, word);
        assert!(found.is_ok(), "`{word}` must resolve");
    }
    // The catalog has both models, so nothing but the harness can refuse these words.
    for word in [
        "gk-bare:grok-4.7",
        "gk-bare:grok-4.7:high",
        "ag-bare:gemini-helium",
    ] {
        let why = match folder.resolve(COMPOSING, word) {
            Ok(seat) => panic!("`{word}` must be refused, not read as `{}`", seat.word()),
            Err(why) => why,
        };
        let told = why.to_lowercase();
        for named in ["claude", "codex", "profile"] {
            assert!(told.contains(named), "`{word}` must name {named}: {why}");
        }
    }
}

/// What ae adds behind the options of a Codex profile.
const CODEX_TAIL: &str = "--ephemeral --skip-git-repo-check -";

/// Whether a refusal names `option` as a whole word, because `-s` is also a part of other words.
fn names_option(why: &str, option: &str) -> bool {
    why.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|word| word == option)
}

/// The sandbox of Codex follows the rulings of 28 December 2026 for a job with a limit. The help
/// of codex-cli 0.180.0 lists both spellings and the three values for `exec` too, so the option
/// stays as it is written, where it is written. Only `-a never` changes its form.
#[test]
fn a_codex_job_keeps_the_sandbox_option_of_its_profile_in_place() {
    let folder = Folder::new();
    for written in [
        "-s read-only",
        "-s workspace-write",
        "-s danger-full-access",
        "--sandbox read-only",
        "--sandbox workspace-write",
        "--sandbox danger-full-access",
        // The approval policy is another setting, on either side.
        "-s read-only -a never",
        "-a never --sandbox workspace-write",
    ] {
        // Before the model on the default account, and as the last option on a second account.
        for (form, account) in [(CODEX, None), (CODEX_LAB, Some(CODEX_STORE))] {
            let command = form.replace('@', written);
            let options = command.split_once(' ').map_or("", |(_, options)| options);
            let job = format!("exec {options} {CODEX_TAIL}")
                .replace("-a never", "-c approval_policy=never");
            let plan = folder.job(&command);
            assert_eq!(plan.args, job.split(' ').collect::<Vec<_>>(), "`{command}`");
            assert_eq!(plan.program, "codex", "`{command}`");
            let env: Vec<_> = account
                .into_iter()
                .map(|(name, path)| (name.to_owned(), path.to_owned()))
                .collect();
            assert_eq!(plan.env, env, "`{command}`");
        }
    }
}

/// `--yolo` switches the sandbox off, so a profile with both contradicts itself, whatever the
/// value and the order. The first two rows are the rule of today for the approval policy.
#[test]
fn a_codex_sandbox_beside_yolo_is_refused_as_conflicting() {
    let folder = Folder::new();
    for written in [
        "--yolo -a never",
        "-a never --yolo",
        "--yolo -s read-only",
        "-s read-only --yolo",
        "--yolo --sandbox danger-full-access",
        "--sandbox danger-full-access --yolo",
        "-s workspace-write -a never --yolo",
    ] {
        let why = folder.refusal(&CODEX.replace('@', written));
        let mut options = written.split(' ').filter(|word| word.starts_with('-'));
        let named = options.any(|option| names_option(&why, option));
        assert!(named, "`{written}`: {why}");
        assert!(why.contains("conflict"), "`{written}` is a conflict: {why}");
    }
}

/// Refused by name before this slice, because no sandbox was accepted, and refused by name after it.
#[test]
fn a_second_a_missing_or_another_codex_sandbox_is_refused_by_name() {
    let folder = Folder::new();
    for (form, written) in [
        // Both spellings are one option.
        (CODEX, "-s read-only -s read-only"),
        (CODEX, "-s read-only --sandbox workspace-write"),
        (CODEX_LAB, "--sandbox read-only -s read-only"),
        (CODEX, "--sandbox read-only -a never --sandbox read-only"),
        // No value: the next word is an option, or there is no next word.
        (CODEX, "-s"),
        (CODEX, "--sandbox -a never"),
        (CODEX_LAB, "-s"),
        (CODEX_LAB, "--sandbox"),
        (CODEX, "-s invented"),
        (CODEX_LAB, "--sandbox invented"),
        (CODEX, "-s Read-Only"),
    ] {
        let why = folder.refusal(&form.replace('@', written));
        let named = names_option(&why, "-s") || names_option(&why, "--sandbox");
        assert!(named, "`{written}`: {why}");
        assert!(!why.contains("invented"), "a value in the refusal: {why}");
    }
    // The other clients gain nothing. The `--sandbox` of Grok and Antigravity has its cells above.
    for (command, option) in [
        ("claude -s read-only --model claude-opus-5-6", "-s"),
        ("cc-lab --sandbox read-only", "--sandbox"),
        ("grok -m grok-4.7 -s read-only", "-s"),
        ("agy --model gemini-helium-medium -s read-only", "-s"),
    ] {
        let why = folder.refusal(command);
        assert!(names_option(&why, option), "`{command}`: {why}");
    }
}

/// The page says how to limit one job although the Codex config of the user allows more.
#[test]
fn the_fleet_page_shows_a_codex_profile_with_a_sandbox() {
    let page = include_str!("../../docs/reference/commands.md");
    let (_, rest) = page
        .split_once("\n## `ae fleet`\n")
        .unwrap_or_else(|| panic!("no section ae fleet"));
    let section = rest.split_once("\n## ").map_or(rest, |(text, _)| text);
    let plain = section.replace('`', "").to_lowercase();
    let flat = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = flat
        .split(". ")
        .any(|sentence| sentence.contains("codex -s read-only") && sentence.contains("config"));
    assert!(said, "no sentence with the example and the config: {flat}");
}
