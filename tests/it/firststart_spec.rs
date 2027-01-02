//! Acceptance (firstrun212, F1 and F3): the first start of ae surprises nobody.
//!
//! ORACLE: the requirement.
//! * Without a config, a command that would start a session asks the questions of `ae init` on a
//!   terminal and then does what was typed. Without a terminal at both ends it writes nothing,
//!   starts nothing and says `No config yet. Run: ae init`.
//! * A config that exists is never touched, and no other command makes one.
//! * A word alone that is a command with two swapped letters, or one of seven words that people
//!   type for a command, does not silently become a session. Every other new name does.
//!
//! Child of `entry_first_use_spec`: real private tmux servers, real launches, real terminals. The
//! agents are scripts that record how they were started.

use std::os::unix::fs::PermissionsExt as _;

use super::*;
use crate::cli::{PANE_PATH, byte_tree, keep_pane_path};
use crate::support::evidence;

const LINE: &str = "No config yet. Run: ae init";
const FIRST_QUESTION: &str = "Lead harness [";

/// Words that people type for a command of ae and that are none.
const NAMED: [&str; 7] = ["start", "new", "attach", "quit", "exit", "kill", "restart"];

/// A rig whose agents are scripts, in front of the system's own tools only, so that no run of this
/// file can reach a real agent of the machine.
struct First {
    rig: Rig,
    path: String,
    /// One line for each start of an agent: its name and its first arguments, which hold the
    /// permissions. A question for its version is no start.
    started: PathBuf,
}

impl First {
    /// A machine with ae, tmux, Claude Code and Codex, and a config only if `config` gives one.
    fn new(tag: &str, project: &str, config: Option<&str>) -> Self {
        let rig = Rig::split(tag, project);
        std::fs::remove_file(rig.home.join("config")).expect("take the config away");
        if let Some(text) = config {
            std::fs::write(rig.home.join("config"), text).expect("the config of this person");
        }
        keep_pane_path(&rig.scratch);
        let tools = rig.scratch.join("tools");
        let bin = rig.scratch.join("bin");
        for dir in [&tools, &bin] {
            std::fs::create_dir_all(dir).expect("a folder on PATH");
        }
        let tmux = ae::doctor::resolve_on_path("tmux").expect("tmux on the test PATH");
        std::os::unix::fs::symlink(tmux, tools.join("tmux")).expect("tmux on this PATH");
        let started = rig.scratch.join("started");
        for tool in ["claude", "codex"] {
            let fake = bin.join(tool);
            let body = format!(
                "#!/bin/sh\ncase \"$1\" in --version) exit 0 ;; esac\n\
                 printf '%s\\n' \"{tool} $1 $2 $3 $4 $5 $6\" >> {}\nexec cat >/dev/null\n",
                quote(&started.display().to_string())
            );
            std::fs::write(&fake, body).expect("a stand-in agent");
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
                .expect("an executable stand-in");
            crate::warm::script(&fake);
        }
        let path = format!("{}:{}:/usr/bin:/bin", bin.display(), tools.display());
        Self { rig, path, started }
    }

    fn config(&self) -> PathBuf {
        self.rig.home.join("config")
    }

    /// `ae args` without a terminal, with the config at `config`.
    fn piped_at(&self, config: &Path, args: &[&str]) -> Ran {
        let mut call = Invocation::new(env!("CARGO_BIN_EXE_ae")).env_cleared();
        for (key, value) in self.rig.env() {
            call = call.env(key, value);
        }
        call = call
            .env("SHELL", "/bin/sh")
            .env("CONFIG_FILE", config)
            .env("PATH", &self.path)
            .env(PANE_PATH, &self.path);
        for arg in args {
            call = call.arg(arg);
        }
        let [out, err] = ["stdout", "stderr"].map(|name| self.rig.scratch.join(name));
        let status = raw::run(&call, &self.rig.project, &out, &err)
            .unwrap_or_else(|why| panic!("the real ae entry: {why}"));
        let code = match status.outcome() {
            ExitOutcome::Code(code) => Some(code),
            ExitOutcome::Signalled => None,
        };
        let [stdout, stderr] = [out, err].map(|path| {
            String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
        });
        Ran {
            code,
            stdout,
            stderr,
        }
    }

    fn piped(&self, args: &[&str]) -> Ran {
        self.piped_at(&self.config(), args)
    }

    /// `ae <words>` typed at a terminal outside tmux. `words` is shell text, so it can take one end
    /// of the terminal away.
    fn typed(&self, tag: &str, path: &str, words: &str) -> Pane {
        let rc = self.rig.scratch.join(format!("{tag}.rc"));
        let line = format!(
            "cd {} && env -u TMUX -u TMUX_PANE PATH={path} {PANE_PATH}={path} {} {words}; \
             printf '%s' \"$?\" > {}; exec cat >/dev/null",
            quote(&self.rig.project.display().to_string()),
            quote(env!("CARGO_BIN_EXE_ae")),
            quote(&rc.display().to_string()),
            path = quote(path),
        );
        Pane {
            id: self.rig.pane(&line),
            rc,
            err: self.rig.scratch.join("the terminal shows it"),
        }
    }

    /// The record of `name` names the project folder. It keeps the spelling of the typed shell, and
    /// on a Mac `/tmp` is a link, so both sides are resolved.
    #[track_caller]
    fn starts_in_the_project(&self, name: &str) {
        let origin = PathBuf::from(self.rig.meta(name, "origin"));
        assert!(origin.is_absolute(), "{}", origin.display());
        let folder = std::fs::canonicalize(&origin).expect("the recorded folder is there");
        assert_eq!(folder, self.rig.canonical_project(), "{name}");
    }

    fn keys(&self, pane: &Pane, keys: &[&str]) {
        let (ok, why) = self
            .rig
            .pane_tmux(&[&["send-keys", "-t", pane.id.as_str()][..], keys].concat());
        assert!(ok, "type {keys:?}: {why}");
    }

    /// The lines that `pane` shows or has shown, a wrapped one as one line.
    fn lines(&self, pane: &Pane) -> Vec<String> {
        let (ok, text) =
            self.rig
                .pane_tmux(&["capture-pane", "-p", "-J", "-S", "-300", "-t", &pane.id]);
        assert!(ok, "capture: {text}");
        text.lines()
            .map(|line| line.trim_end().to_owned())
            .filter(|line| !line.is_empty())
            .collect()
    }

    fn until(&self, pane: &Pane, why: &str, met: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + WAIT;
        loop {
            let text = self.lines(pane).join("\n");
            if met(&text) {
                return text;
            }
            assert!(Instant::now() < end, "{why}:\n{text}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn lives(&self, name: &str) -> bool {
        self.rig.tmux(&["has-session", "-t", &format!("={name}")]).0
    }

    /// The machine goes down one minute after the last sign of life of session `name`.
    fn crash(&self, name: &str) {
        let now = ae::time::Timestamp::now().epoch();
        let dir = self.rig.home.join("sessions").join(name);
        std::fs::write(dir.join(".launch-attempt"), format!("{}\n", now - 600))
            .expect("a launch ten minutes ago");
        let beat = std::fs::File::create(dir.join(".watchdog-beat")).expect("the last beat");
        let at = u64::try_from(now - 60).expect("a positive epoch");
        beat.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(at))
            .expect("a beat one minute ago");
        let (ok, pid) = self.rig.tmux(&["display-message", "-p", "#{pid}"]);
        let pid = pid.trim().parse::<u32>().expect("the private server's pid");
        assert!(ok && pid > 1, "a proven private server");
        let _ = self.rig.tmux(&["run-shell", &format!("kill -KILL {pid}")]);
        evidence("the private server is gone", || {
            match self.rig.tmux(&["list-sessions"]) {
                (false, _) => Ok(()),
                (true, names) => Err(names),
            }
        });
    }

    fn starts(&self) -> String {
        std::fs::read_to_string(&self.started).unwrap_or_default()
    }

    /// No config, no session in the record or in tmux, and no agent.
    #[track_caller]
    fn untouched(&self, by: &str) {
        assert!(!self.config().exists(), "{by}: a config was written");
        self.nothing_started(by);
    }

    #[track_caller]
    fn nothing_started(&self, by: &str) {
        assert!(
            self.rig.recorded().is_empty(),
            "{by}: {:?}",
            self.rig.recorded()
        );
        let (ok, sessions) = self.rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
        assert!(!ok, "{by}: tmux runs {sessions}");
        assert_eq!(self.starts(), "", "{by}: an agent was started");
    }

    /// `ae` refused in words: the one line on its own and the way for a script.
    #[track_caller]
    fn sent_to_init(run: &Ran, by: &str) {
        assert!(
            run.code.is_some_and(|code| code != 0),
            "{by}: {:?}",
            run.code
        );
        assert_eq!(
            run.stderr.lines().filter(|line| *line == LINE).count(),
            1,
            "{by}: {}",
            run.stderr
        );
        assert!(run.stderr.contains("ae init --yes"), "{by}: {}", run.stderr);
    }
}

// ─── F1: no config yet ───────────────────────────────────────────────────

/// A person types what they want, answers the questions of `ae init` once and gets it, with the
/// answers in force.
///
/// RED on `306f9b936`: no question, and the agents start with every permission.
///
/// Kills: a start before the answer, a start on another config than the one just written, a second
/// command to type, and a silent jump into the questions.
#[test]
fn firststart_a_terminal_answers_init_once_and_gets_what_it_typed() {
    for (tag, words, name) in [("named", "my-app", "my-app"), ("bare", "", "garden")] {
        let first = First::new(tag, "garden", None);
        let pane = first.typed(tag, &first.path, words);
        let text = first.until(&pane, "the first question of ae init", |text| {
            text.contains(FIRST_QUESTION)
        });
        let (said, _) = text
            .split_once("claude    executable found")
            .unwrap_or_else(|| panic!("{tag}: no list of the tools:\n{text}"));
        assert_eq!(said.lines().count(), 1, "{tag}: one line first: {said:?}");
        assert!(said.contains("No config yet"), "{tag}: {said:?}");
        first.untouched(tag);

        // Lead (3), colead (1) and orchestrator (3) by their defaults, then the permissions, and
        // the default palette.
        first.keys(&pane, &["Enter"; 7]);
        first.keys(&pane, &["n", "o", "Enter", "Enter"]);
        first
            .rig
            .wait(&pane.id, "the app on the session", |screen| {
                lands(screen, name)
            });
        assert_eq!(first.rig.quit(&pane), "0", "{tag}");
        let text = first.lines(&pane).join("\n");
        assert!(text.contains("Wrote config to"), "{tag}:\n{text}");
        assert!(!text.contains("Created default config"), "{tag}:\n{text}");

        let config = std::fs::read_to_string(first.config()).expect("the answers");
        assert!(config.starts_with("# written by ae init on "), "{config}");
        assert_eq!(first.rig.recorded(), [name]);
        first.starts_in_the_project(name);
        evidence("the lead of the answers", || {
            let starts = first.starts();
            if starts.starts_with("claude ") {
                Ok(())
            } else {
                Err(starts)
            }
        });
        let starts = first.starts();
        for open in ["bypassPermissions", "--yolo", "-a never"] {
            assert!(!config.contains(open), "{tag}: {config}");
            assert!(!starts.contains(open), "{tag}: {starts}");
        }
    }
}

/// RED on `306f9b936`: each of them gets a config and a session.
///
/// Kills: a start after aborted questions, a default config as the way out, a lock or a folder
/// that stays, and questions that no answer can settle.
#[test]
fn firststart_aborted_questions_write_and_start_nothing() {
    let first = First::new("aborted", "garden", None);
    let before = byte_tree(&first.rig.home);
    let tools = first.rig.scratch.join("tools").display().to_string();
    for (tag, words, path, keys) in [
        (
            "wrong",
            "my-app",
            &first.path,
            &["x", "Enter", "x", "Enter", "x", "Enter"][..],
        ),
        ("silent", "my-app", &first.path, &["Enter"; 10]),
        ("closed", "my-app", &first.path, &["C-d"]),
        ("bare", "", &first.path, &["C-d"]),
        ("toolless", "my-app", &tools, &[]),
    ] {
        let pane = first.typed(tag, path, words);
        if keys.is_empty() {
            first.until(&pane, "the way to a tool", |text| {
                text.contains("Install one of them")
            });
        } else {
            first.until(&pane, "the first question", |text| {
                text.contains(FIRST_QUESTION)
            });
            first.keys(&pane, keys);
        }
        assert_ne!(pane.code(), "0", "{tag}");
        first.untouched(tag);
        if !words.is_empty() {
            assert_eq!(byte_tree(&first.rig.home), before, "{tag}");
        }
    }
}

/// RED on `306f9b936`: each of them gets a config that lets agents act without asking.
///
/// Kills: a default config for a script, a question to nobody, and a route past the check.
#[test]
fn firststart_without_a_terminal_ae_names_init_and_writes_nothing() {
    let first = First::new("piped", "garden", None);
    let before = byte_tree(&first.rig.home);
    for args in [
        &["my-app"][..],
        &["my-app", "--no-attach"],
        &["--local", "my-app", "--no-attach"],
        &["my-app", "--lead", "opus56x", "--no-attach"],
        &["orchestrator", "--no-attach"],
    ] {
        let run = first.piped(args);
        let by = args.join(" ");
        First::sent_to_init(&run, &by);
        assert!(!run.stdout.contains(FIRST_QUESTION), "{by}: {}", run.stdout);
        first.untouched(&by);
        assert_eq!(byte_tree(&first.rig.home), before, "{by}");
    }
}

/// RED on `306f9b936`.
///
/// Kills: a check of one end of the terminal only. The questions would go into the pipe, or the
/// answers would come from a file.
#[test]
fn firststart_half_a_terminal_is_no_terminal() {
    let first = First::new("half", "garden", None);
    for (tag, words) in [
        ("input", "my-app --no-attach </dev/null"),
        ("output", "my-app --no-attach | cat"),
    ] {
        let pane = first.typed(tag, &first.path, words);
        pane.code();
        let lines = first.lines(&pane);
        assert!(lines.iter().any(|line| line == LINE), "{tag}: {lines:?}");
        assert!(
            !lines.iter().any(|line| line.contains(FIRST_QUESTION)),
            "{tag}: {lines:?}"
        );
        first.untouched(tag);
    }
}

/// CONTROL: a config that stands is the person's own, whatever is in it.
///
/// Kills: questions or a new file for an old, a broken or an empty config, and a check of the
/// default place when `CONFIG_FILE` names another one.
#[test]
fn firststart_a_config_that_exists_is_neither_asked_about_nor_changed() {
    let old = "[agents]\nlead = claude\n";
    for (tag, text) in [
        ("old", old),
        ("broken", "[[[ no config\n\u{7f}=\n"),
        ("empty", ""),
    ] {
        let first = First::new(tag, "garden", Some(text));
        let run = first.piped(&["my-app", "--no-attach"]);
        let said = format!("{}{}", run.stdout, run.stderr);
        assert!(!said.contains("No config yet"), "{tag}: {said}");
        let kept = std::fs::read_to_string(first.config()).expect("the same config");
        assert_eq!(kept, text, "{tag}");
    }

    let first = First::new("oldterm", "garden", Some(old));
    let pane = first.typed("oldterm", &first.path, "my-app");
    pane.code();
    let lines = first.lines(&pane).join("\n");
    for asked in ["No config yet", FIRST_QUESTION] {
        assert!(!lines.contains(asked), "{lines}");
    }

    let first = First::new("elsewhere", "garden", None);
    let named = first.rig.scratch.join("named.config");
    std::fs::write(&named, CONFIG).expect("the named config");
    let run = first.piped_at(&named, &["my-app", "--no-attach"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(first.rig.recorded(), ["my-app"]);
    assert!(!first.config().exists(), "a second config");
    assert_eq!(std::fs::read_to_string(&named).expect("kept"), CONFIG);
}

/// A config can go away later. To look at a session that runs starts nothing. To start a stopped
/// one follows the rule of a new one.
///
/// RED on `306f9b936`: both write the default config.
///
/// Kills: a refusal to attach, and a resume that writes the open config by itself.
#[test]
fn firststart_a_running_session_needs_no_config_and_a_stopped_one_does() {
    let first = First::new("gone", "garden", Some(CONFIG));
    let args = ["my-app", "--no-attach"];
    let run = first.piped(&args);
    assert_eq!(run.code, Some(0), "SETUP: {}", run.stderr);
    std::fs::remove_file(first.config()).expect("the config goes away");

    let run = first.piped(&args);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stdout.contains("Session 'my-app' is running"),
        "{}",
        run.stdout
    );
    assert!(!first.config().exists(), "an attach wrote a config");

    assert!(first.rig.tmux(&["kill-session", "-t", "=my-app"]).0);
    let run = first.piped(&args);
    First::sent_to_init(&run, "a resume");
    assert!(!first.config().exists(), "a resume wrote a config");
    assert!(!first.lives("my-app"), "a resume without a config");
}

/// The machine went down while a session ran, and the config is gone. A restore collects what its
/// launches say, so a question in there is one that nobody sees while `ae` waits for the answer.
///
/// RED on `306f9b936`: no question, and the restore says that the config cannot be read.
///
/// Kills: a question into the collected output, and a start after aborted questions.
#[test]
fn firststart_a_restore_without_a_config_asks_where_the_person_sees_it() {
    let first = First::new("restore", "garden", Some(CONFIG));
    let run = first.piped(&["my-app", "--no-attach"]);
    assert_eq!(run.code, Some(0), "SETUP: {}", run.stderr);
    first.crash("my-app");
    std::fs::remove_file(first.config()).expect("the config goes away");

    let pane = first.typed("restore", &first.path, "");
    first.until(&pane, "the first question of ae init", |text| {
        text.contains(FIRST_QUESTION)
    });
    first.keys(&pane, &["C-d"]);
    assert_ne!(pane.code(), "0");
    assert!(!first.config().exists(), "aborted questions wrote a config");
    assert!(!first.lives("my-app"), "aborted questions restored");

    let run = first.piped(&[]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(run.code.is_some_and(|code| code != 0), "{said}");
    assert!(said.contains(LINE), "{said}");
    assert!(!said.contains(FIRST_QUESTION), "{said}");
    assert!(!first.config().exists(), "a script wrote a config");
    assert!(!first.lives("my-app"), "a script restored");
}

/// The commands that never made a config still make none and say nothing about it. Only doctor,
/// which is asked about the config, has a new sentence.
///
/// RED on `306f9b936`, in the last part: doctor says "cannot be read".
///
/// Kills: the questions in front of every command, and the same new sentence for a config that is
/// there and cannot be read.
#[test]
fn firststart_other_commands_make_no_config_and_doctor_says_what_to_do() {
    let first = First::new("others", "garden", None);
    for args in [
        &["version"][..],
        &["help"],
        &["list"],
        &["next"],
        &["brief", "--all"],
        &["stop", "my-app"],
    ] {
        let run = first.piped(args);
        let said = format!("{}{}", run.stdout, run.stderr);
        assert!(!said.contains("No config yet"), "{args:?}: {said}");
        first.untouched(&args.join(" "));
    }

    let row = |report: &str| {
        let row = report
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some("config"));
        row.unwrap_or_else(|| panic!("no config row: {report}"))
            .to_owned()
    };
    let absent = row(&first.piped(&["doctor"]).stdout);
    assert!(absent.contains(LINE), "{absent}");
    assert!(absent.starts_with("FAIL"), "{absent}");
    assert!(!absent.contains("cannot be read"), "{absent}");
    first.untouched("doctor");

    std::fs::create_dir(first.config()).expect("a folder in the place of the config");
    let there = row(&first.piped(&["doctor"]).stdout);
    assert!(there.contains("cannot be read"), "{there}");
    assert!(!there.contains("No config yet"), "{there}");
}

// ─── F3: a word that was meant for ae ────────────────────────────────────

/// RED on `306f9b936`: each word becomes a session with an agent in it.
///
/// Kills: a list of typed examples in place of the rule for swapped letters, a hint at a command
/// that was retired, and a refusal without a way to get that name.
#[test]
fn firststart_a_mistyped_command_without_a_terminal_starts_nothing() {
    let first = First::new("typo", "garden", Some(CONFIG));
    let swapped = [
        ("lsit", &["ae list"][..]),
        ("statsu", &["ae list", "ae stats"]),
        ("verison", &["ae version"]),
        ("caht", &["ae chat"]),
        ("wbe", &["ae web"]),
        ("sl", &["ae ls", "ae list"]),
    ];
    let none: &[&str] = &[];
    let named = NAMED.map(|word| (word, none));
    for (word, meant) in swapped.into_iter().chain(named) {
        let run = first.piped(&[word]);
        assert!(
            run.code.is_some_and(|code| code != 0),
            "{word}: {}{}",
            run.stdout,
            run.stderr
        );
        for fact in [format!("No session '{word}'"), format!("ae {word} --local")] {
            assert!(run.stderr.contains(&fact), "{word}: {}", run.stderr);
        }
        if !meant.is_empty() {
            let hint = run.stderr.split_once("Did you mean ");
            let hint = hint.unwrap_or_else(|| panic!("{word}: {}", run.stderr)).1;
            let fits = |command: &&str| {
                hint.strip_prefix(*command)
                    .is_some_and(|rest| !rest.starts_with(|ch: char| ch.is_ascii_alphanumeric()))
            };
            assert!(meant.iter().any(fits), "{word}: {hint}");
        }
        first.nothing_started(word);
    }

    // The way that the refusal names is real.
    for word in ["lsit", "start"] {
        let run = first.piped(&[word, "--local"]);
        assert!(first.lives(word), "{word}: {}{}", run.stdout, run.stderr);
    }
    assert_eq!(first.rig.recorded(), ["lsit", "start"]);
}

/// The question stands in the words of the requirement, and only "yes" starts something.
///
/// RED on `306f9b936`: the app opens on a new session.
///
/// Kills: Enter as a yes, a yes that does not start the session in the folder of the question, and
/// a question for somebody who cannot answer.
#[test]
fn firststart_a_mistyped_command_at_a_terminal_asks_first() {
    let first = First::new("ask", "garden", Some(CONFIG));
    let asked = |text: &str| text.lines().any(|line| line.ends_with("? [y/N]"));
    for (tag, word, keys) in [
        ("no", "lsit", &["n", "Enter"][..]),
        ("enter", "lsit", &["Enter"]),
        ("closed", "lsit", &["C-d"]),
        ("named", "start", &["n", "Enter"]),
    ] {
        let pane = first.typed(tag, &first.path, word);
        let text = first.until(&pane, "the question", asked);
        let question = text.lines().last().unwrap_or_default();
        let (start, rest) = question
            .split_once(&format!(" Start a new session '{word}' in "))
            .unwrap_or_else(|| panic!("{tag}: {question:?}"));
        if word == "lsit" {
            assert_eq!(start, "No session 'lsit'. Did you mean ae list?");
        } else {
            assert!(start.starts_with("No session 'start'."), "{question:?}");
        }
        assert!(rest.ends_with("garden? [y/N]"), "{tag}: {question:?}");
        first.keys(&pane, keys);
        pane.code();
        first.nothing_started(tag);
    }

    let pane = first.typed("half", &first.path, "lsit </dev/null");
    pane.code();
    let text = first.lines(&pane).join("\n");
    assert!(!asked(&text) && text.contains("ae lsit --local"), "{text}");
    first.nothing_started("half a terminal");

    let pane = first.typed("yes", &first.path, "lsit");
    first.until(&pane, "the question", asked);
    first.keys(&pane, &["y", "Enter"]);
    first
        .rig
        .wait(&pane.id, "the app on the session", |screen| {
            lands(screen, "lsit")
        });
    assert_eq!(first.rig.quit(&pane), "0");
    assert_eq!(first.rig.recorded(), ["lsit"]);
    first.starts_in_the_project("lsit");
}

/// CONTROL: people type new names every day. An ordinary new name needs no question.
///
/// Kills: a rule for one wrong, missing or added letter.
#[test]
fn firststart_every_other_new_name_starts_at_once() {
    let first = First::new("names", "garden", Some(CONFIG));
    let names = ["ae-dev", "api", "docter", "feature", "lst", "reset", "team"];
    for name in names {
        let run = first.piped(&[name]);
        assert!(first.lives(name), "{name}: {}{}", run.stdout, run.stderr);
        assert!(!run.stderr.contains("No session"), "{name}: {}", run.stderr);
    }
    assert_eq!(first.rig.recorded(), names);

    let pane = first.typed("term", &first.path, "profiler");
    first.rig.wait(&pane.id, "the app at once", |screen| {
        lands(screen, "profiler")
    });
    assert_eq!(first.rig.quit(&pane), "0");
}

/// CONTROL: a session of that name is meant, also when it is stopped or in the archive.
///
/// Kills: a question or a refusal for a name that the person already used.
#[test]
fn firststart_a_known_name_opens_as_before_although_it_looks_mistyped() {
    let first = First::new("known", "garden", Some(CONFIG));
    let opens = |by: &str| {
        let run = first.piped(&["lsit"]);
        assert!(first.lives("lsit"), "{by}: {}{}", run.stdout, run.stderr);
        assert!(!run.stderr.contains("No session"), "{by}: {}", run.stderr);
    };
    let run = first.piped(&["lsit", "--local", "--no-attach"]);
    assert_eq!(run.code, Some(0), "SETUP: {}", run.stderr);
    opens("running");
    assert!(first.rig.tmux(&["kill-session", "-t", "=lsit"]).0);
    opens("stopped");
    let run = first.piped(&["end", "-f", "--keep-history", "lsit"]);
    assert_eq!(run.code, Some(0), "SETUP: {}{}", run.stdout, run.stderr);
    assert!(
        first.rig.recorded().is_empty() && !first.lives("lsit"),
        "SETUP: it ended"
    );
    opens("archived");
}

/// Without a config, a person who meant `ae list` is not led through the questions of `ae init`.
///
/// RED on `306f9b936`.
///
/// Kills: the questions in front of the one that can end the command.
#[test]
fn firststart_the_mistyped_word_is_settled_before_the_config() {
    let first = First::new("both", "garden", None);
    let pane = first.typed("both", &first.path, "lsit");
    let text = first.until(&pane, "the question about the word", |text| {
        text.lines().any(|line| line.ends_with("? [y/N]"))
    });
    assert!(!text.contains(FIRST_QUESTION), "{text}");
    first.keys(&pane, &["n", "Enter"]);
    pane.code();
    first.untouched("no");

    let pane = first.typed("then", &first.path, "lsit");
    first.until(&pane, "the question about the word", |text| {
        text.lines().any(|line| line.ends_with("? [y/N]"))
    });
    first.keys(&pane, &["y", "Enter"]);
    first.until(&pane, "then the questions of ae init", |text| {
        text.contains(FIRST_QUESTION)
    });
    first.untouched("before the answers");
}
