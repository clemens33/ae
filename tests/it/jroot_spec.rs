//! Acceptance of the slice jroot, part 1: the `ae` that an agent is told to run.
//!
//! ORACLE: the contract of the slice. The machine is the reported one: an installed ae, which the
//! shell of an agent finds first, and a session of a second ae with a state root of its own. The
//! command that ae orders is taken from the text that the tool received and run in that shell.

use std::path::{Path, PathBuf};

use super::Install;

const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";
const LOST: &str = "CONVERSATION: your previous conversation was not resumed: no id was recorded for it. This start opened a fresh one. Before any other work run: ";
const PACK: &str =
    " — it holds your notes and your open requests; do not repeat what it shows as done.";

/// A session `fixture` with one lead, whose tool writes down what it receives.
struct World<'a> {
    install: &'a Install,
    /// The core that starts the seat.
    core: PathBuf,
    /// The state root that the session belongs to.
    root: String,
    dir: PathBuf,
    argv: PathBuf,
}

impl<'a> World<'a> {
    /// The session of a second ae, which nobody installed. Its folder has a space in its name.
    fn of_a_second_ae(install: &'a Install) -> Self {
        let tools = install.scratch.join("my tools");
        assert!(std::fs::create_dir_all(&tools).is_ok(), "a second folder");
        let core = tools.join("ae-core");
        let copied = std::fs::copy(install.core(), &core);
        assert!(copied.is_ok(), "a second core");
        let core = std::fs::canonicalize(&core).unwrap_or(core);
        Self::new(install, core, &install.scratch.join("world"))
    }

    fn new(install: &'a Install, core: PathBuf, root: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let [project, bin] = ["project", "bin"].map(|name| install.scratch.join(name));
        let dir = root.join("sessions/fixture");
        for path in [&project, &bin, &dir] {
            assert!(std::fs::create_dir_all(path).is_ok(), "a fixture folder");
        }
        let tool = bin.join("claude");
        let argv = install.scratch.join("argv");
        let config = install.scratch.join("config");
        let body = format!("#!/bin/sh\nprintf '%s\\0' \"$@\" > '{}'\n", argv.display());
        let meta = format!(
            "schema=2\nmode=local\nlayout=vertical\nsession=fixture\nsession_id={LAUNCH}\n\
             origin={0}\nwork_dir={0}\nconfig={1}\nseat.main=lead\nprofile.main=test\n\
             agent_bin.main=claude\nlaunch_id.main={LAUNCH}\n",
            project.display(),
            config.display(),
        );
        let profile = format!("[profiles]\ntest = \"{}\"\n", tool.display());
        for (path, text) in [(&tool, body), (&config, profile), (&dir.join("meta"), meta)] {
            assert!(std::fs::write(path, text).is_ok(), "{}", path.display());
        }
        let mode = std::fs::Permissions::from_mode(0o755);
        assert!(std::fs::set_permissions(&tool, mode).is_ok(), "a tool");
        Self {
            install,
            core,
            root: root.display().to_string(),
            dir,
            argv,
        }
    }

    /// Run the core of the session as its pane does.
    fn run(&self, argv: &[&str]) -> String {
        let door = [("AE_HOME", self.root.as_str())];
        let (code, stdout, stderr) = self.install.run_as(&self.core, &door, argv);
        assert_eq!(code, Some(0), "{argv:?}: {stderr}");
        stdout
    }

    /// The text that a start hands the lead.
    fn start(&self) -> String {
        let _ = std::fs::remove_file(&self.argv);
        self.run(&[ae::cli::RUN, &self.dir.display().to_string(), "main"]);
        let words = std::fs::read_to_string(&self.argv).unwrap_or_default();
        let mut words = words.split('\0');
        let found = words.any(|word| word == "--append-system-prompt");
        assert!(found, "the tool received a system text");
        words.next().unwrap_or_default().to_owned()
    }

    /// The instructions of the lead, as the watchdog compares them.
    fn instructions(&self) -> String {
        let [dir, project, config] = [
            self.dir.clone(),
            self.install.scratch.join("project"),
            self.install.scratch.join("config"),
        ]
        .map(|path| path.display().to_string());
        self.run(&[
            ae::cli::CONTEXT,
            &dir,
            "fixture",
            &project,
            "main",
            "--global",
            &config,
        ])
    }

    /// The lead ran before, and nobody recorded its conversation.
    fn lose(&self) {
        let marker = self.dir.join("launch.main.started");
        assert!(std::fs::write(marker, "").is_ok(), "a start marker");
        let set = ae::meta::rewrite(&self.dir, "harness_session.main", Some("pending"));
        assert!(set.is_ok(), "a conversation without an id");
    }

    /// The digest of the instructions that the last start recorded.
    fn recorded(&self) -> String {
        let meta = std::fs::read_to_string(self.dir.join("meta")).unwrap_or_default();
        let mut rows = meta
            .lines()
            .filter_map(|line| line.strip_prefix("instructions.main="));
        rows.next_back().unwrap_or_default().to_owned()
    }

    /// One line of the agent in its own shell, which finds the installed ae first.
    fn shell(&self, line: &str) -> (Option<i32>, String, String) {
        let installed = self.install.home.join(".local/bin");
        let path = format!("{}:/usr/bin:/bin", installed.display());
        let doors = [("AE_HOME", self.root.as_str()), ("PATH", path.as_str())];
        self.install
            .run_as(Path::new("/bin/sh"), &doors, &["-c", line])
    }
}

#[test]
fn the_command_after_a_lost_conversation_reaches_its_own_state_root() {
    let install = Install::plant("jroot-lost");
    let world = World::of_a_second_ae(&install);
    let plain = "ae brief 'fixture' --seat 'lead'";
    let (_, _, other) = world.shell(plain);
    assert!(
        other.contains("no session named fixture"),
        "control: a plain ae is the installed one: {other}"
    );

    world.lose();
    let text = world.start();
    let order = text
        .split_once(LOST)
        .and_then(|(_, rest)| rest.split_once(PACK))
        .map_or_else(|| panic!("an order in {text}"), |(order, _)| order);
    let (code, pack, stderr) = world.shell(order);
    assert!(
        code == Some(0) && pack.starts_with("# seed pack — fixture / lead\n"),
        "{order}: {pack}{stderr}"
    );
    let named = format!("'{}' brief 'fixture' --seat 'lead'", world.core.display());
    assert_eq!(order, named);
}

#[test]
fn a_start_names_its_core_once_and_outside_the_measured_instructions() {
    let install = Install::plant("jroot-start");
    let world = World::of_a_second_ae(&install);
    let instructions = world.instructions();
    let line = format!(
        " --- Use '{}' for every ae command in this session.",
        world.core.display()
    );
    let text = world.start();
    assert_eq!(
        text.strip_prefix(instructions.as_str()),
        Some(line.as_str()),
        "the instructions, then the line, then nothing"
    );
    // A path inside the measured text would refresh every seat after each rebuild.
    let digest = ae::install::sha256_hex(instructions.as_bytes());
    assert_eq!(world.recorded(), format!("{LAUNCH}:{digest}"));

    world.lose();
    let text = world.start();
    let lost = format!("{instructions}{line} {LOST}");
    assert!(text.starts_with(&lost), "the line stands before: {text}");
}

/// Green before and after: an installed ae adds no character.
#[test]
fn an_installed_ae_keeps_the_short_command_and_adds_no_line() {
    let install = Install::plant("jroot-installed");
    let world = World::new(&install, install.core(), &install.home.join(".ae"));
    let instructions = world.instructions();
    assert_eq!(world.start(), instructions);
    world.lose();
    let order = "ae brief 'fixture' --seat 'lead'";
    assert_eq!(world.start(), format!("{instructions} {LOST}{order}{PACK}"));
}

#[test]
fn the_short_form_says_that_it_ignores_another_state_root() {
    let install = Install::plant("jroot-short");
    let home = std::fs::canonicalize(&install.home).unwrap_or_else(|_| install.home.clone());
    let sessions = home.join(".ae/sessions");
    assert!(std::fs::create_dir_all(sessions.join("demo")).is_ok());
    let other = install.scratch.join("world").display().to_string();
    let root = [("AE_HOME", other.as_str())];
    let notice = format!("ae: ignoring inherited AE_HOME={other}\n");

    let there = install.run(&root, &["@demo", "memo", "read"]);
    assert_eq!(there, (Some(0), String::new(), notice.clone()));
    let missing = format!(
        "{notice}ae: no session 'toy' under {}.\n",
        sessions.display()
    );
    let gone = install.run(&root, &["@toy", "memo", "read"]);
    assert_eq!(gone, (Some(1), String::new(), missing));

    // The other ignored names stand in the same line, as in the long form.
    let both = [root[0], ("AE_TMUX_SERVER", "/nowhere/tmux.sock")];
    let (_, _, long) = install.run(&both, &["list"]);
    let line = long.split_inclusive('\n').next().unwrap_or_default();
    assert!(line.contains(" AE_TMUX_SERVER="), "control: {long}");
    let short = install.run(&both, &["@demo", "memo", "read"]);
    assert_eq!(short, (Some(0), String::new(), line.to_owned()));
}

/// Green before and after.
#[test]
fn the_short_form_stays_silent_without_another_state_root() {
    let install = Install::plant("jroot-silent");
    let own = install.home.join(".ae");
    assert!(std::fs::create_dir_all(own.join("sessions/demo")).is_ok());
    let [same, slash] = ["", "/"].map(|end| format!("{}{end}", own.display()));
    let silent = (Some(0), String::new(), String::new());
    for door in [
        ("AE_HOME", same.as_str()),
        ("AE_HOME", slash.as_str()),
        ("CONFIG_FILE", "/nowhere/config"),
        ("AE_TMUX_SERVER", "/nowhere/tmux.sock"),
    ] {
        let said = install.run(&[door], &["@demo", "memo", "read"]);
        assert_eq!(said, silent, "{door:?}");
    }
    // A malformed call is judged before any state is read. A link names its own session.
    let other = install.scratch.join("world").display().to_string();
    let root = [("AE_HOME", other.as_str())];
    let (code, _, stderr) = install.run(&root, &["@demo"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("ae: '@demo' names no helper."),
        "{stderr}"
    );
    let link = install.helper("memo");
    assert_eq!(install.run_as(&link, &root, &["read"]), silent);
}
