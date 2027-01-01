//! `ae features`: the switches for new behaviour, through the real binary and the config file.
//!
//! The contract: a `[features]` section in the GLOBAL config alone, `<name> = on` or `off`, and
//! every name but `lean` off without a row. `ae features` prints one line per name with its value
//! and where that value comes from. `ae features <name> on|off` changes that one value and no
//! other byte, replaces the file whole and leaves no backup. A name this release does not know is
//! one warning and stops nothing.
//!
//! Every config lives in a scratch state root and the runner's tmux server does not exist, so a
//! binary without the command, which reads `features` as a session name, starts nothing. The one
//! real launch has a private server.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and inspect configs in process-owned scratch homes"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use super::cli::{OwnedScratch, ae};

/// Exit code, stdout, stderr.
type Answer = (Option<i32>, String, String);

/// A config a launch accepts, without a `[features]` section.
const LAUNCHABLE: &str = "[profiles]\nidle = \"sleep 600\"\n[roster]\nlead = idle\n\
    [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
    auto_upgrade = off\n";

/// The names that stay. `store` is retired.
const KEPT: [&str; 9] = [
    "compose",
    "fleet",
    "lean",
    "worktree",
    "slim",
    "direct",
    "filestate",
    "hookstate",
    "cards",
];

/// A hand-edited config: a CRLF line, odd blanks, a trailing comment, an unknown name, the same
/// key in another section and in the text of a prompt, and no newline at the end.
const EDITED: &str = "# mine\r\n[features]\ncompose=off\n  fleet   =   off   # until the review\n\
    warp = on\n\n[workspace]\nfleet = off\nmain = lead\n[prompt]\ninstructions = \"\"\"\n\
    [features]\nfleet = off\n\"\"\"";

/// What the template carries between the last line of `[workspace]` and `[prompt]`.
const TEMPLATE_BLOCK: &str = "\n# [features]\n\
    # Only lean is on by default. `ae features` lists every name and\n\
    # `ae features <name> on` sets it here. Global-only, exact lowercase on or off.\n\
    # compose = on\n";

/// One state root with its global config, and a project folder to type commands in.
struct Switches {
    scratch: OwnedScratch,
}

impl Switches {
    /// `config` is the text of the global config, or `None` for a machine without one.
    fn new(tag: &str, config: Option<&str>) -> Self {
        let rig = Self {
            scratch: OwnedScratch::root("switch", tag),
        };
        for dir in ["home", "state/sessions", "work/.ae"] {
            let made = std::fs::create_dir_all(rig.scratch.join(dir));
            assert!(made.is_ok(), "{dir}: {made:?}");
        }
        if let Some(text) = config {
            rig.write(text);
        }
        rig
    }

    fn config(&self) -> PathBuf {
        self.scratch.join("state/config")
    }

    fn write(&self, text: &str) {
        assert!(std::fs::write(self.config(), text).is_ok(), "the config");
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.config()).unwrap_or_else(|why| panic!("the config: {why}"))
    }

    fn run(&self, args: &[&str]) -> Answer {
        self.run_with(args, &[])
    }

    fn run_with(&self, args: &[&str], env: &[(&str, PathBuf)]) -> Answer {
        let mut command = ae();
        command
            .env("HOME", self.scratch.join("home"))
            .env("AE_HOME", self.scratch.join("state"))
            .current_dir(self.scratch.join("work"))
            .args(args);
        for (name, value) in env {
            command.env(name, value);
        }
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// What `ae features` says of `compose` and of `fleet`, each as `<value> <source>`.
    fn listed(&self) -> [String; 2] {
        let answer = self.run(&["features"]);
        ["compose", "fleet"].map(|name| row(&answer, name))
    }

    /// `ae doctor` over `config`: its exit code and its warnings.
    fn doctor(&self, config: &str) -> (Option<i32>, Vec<String>) {
        self.write(config);
        let (code, stdout, stderr) = self.run(&["doctor"]);
        assert!(stdout.starts_with("ae doctor\n"), "{stdout}{stderr}");
        let warnings = stdout.lines().filter(|line| line.starts_with("WARN"));
        (code, warnings.map(str::to_owned).collect())
    }

    /// Every copy a switch left beside the config. The lock of the config writers may stay.
    fn leftovers(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.scratch.join("state")) else {
            panic!("the state root");
        };
        entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "config" && name.contains("config") && !name.contains(".lock"))
            .collect()
    }
}

/// The words of a text, whatever separates them.
fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether `text` says these words in this order, whatever stands between them.
fn in_order(text: &str, expected: &[&str]) -> bool {
    let mut said = words(text).into_iter();
    expected
        .iter()
        .all(|word| said.any(|spoken| spoken == *word))
}

/// What a listing says of `name`, as `<value> <source>`. It takes exactly one line that starts
/// with the name and goes on after the source with a summary.
fn row((code, stdout, stderr): &Answer, name: &str) -> String {
    let mut rows = stdout
        .lines()
        .map(words)
        .filter(|line| line.first() == Some(&name));
    let (first, second) = (rows.next(), rows.next());
    match (code, first.as_deref(), second) {
        (Some(0), Some([_, value, source, _, ..]), None) => format!("{value} {source}"),
        _ => format!("no single row, exit {code:?}: {stdout}{stderr}"),
    }
}

/// The lines that `after` adds to `before`, blank ones left out, or `None` when a line of
/// `before` is gone, changed or moved.
fn added<'a>(before: &str, after: &'a str) -> Option<Vec<&'a str>> {
    let mut kept = before.split_terminator('\n').peekable();
    let mut extra = Vec::new();
    for line in after.split_terminator('\n') {
        if kept.next_if_eq(&line).is_none() && !line.trim().is_empty() {
            extra.push(line.trim());
        }
    }
    kept.next().is_none().then_some(extra)
}

/// The lines of an answer, on either stream, that name `what`.
fn naming<'a>((_, stdout, stderr): &'a Answer, what: &str) -> Vec<&'a str> {
    stdout
        .lines()
        .chain(stderr.lines())
        .filter(|line| line.contains(what))
        .collect()
}

/// The lines of an answer, on either stream, that say that `store` is retired.
fn retirements((_, stdout, stderr): &Answer) -> Vec<&str> {
    stdout
        .lines()
        .chain(stderr.lines())
        .filter(|line| {
            let lower = line.to_lowercase();
            let said = words(&lower);
            said.contains(&"store") && said.contains(&"retired")
        })
        .collect()
}

/// A retirement line is no unknown name and no typo, and it invites nobody back.
fn plain(line: &str) -> bool {
    ["unknown", "needs on or off", "features store", "sqlite3"]
        .iter()
        .all(|wrong| !line.contains(wrong))
}

/// The config is read by each command, so a hand edit counts at once, and a listing never writes.
#[test]
fn features_lists_each_name_with_its_value_and_where_the_value_comes_from() {
    let rig = Switches::new("list", None);
    let mut wrong = Vec::new();
    let mut judge = |config: &str, compose: &str, fleet: &str| {
        let [first, second] = rig.listed();
        if !(first.starts_with(compose) && second.starts_with(fleet)) {
            wrong.push(format!("{config:?}: compose {first}; fleet {second}"));
        }
    };
    judge("no config", "off default", "off default");
    let created = rig.config().exists();
    for (config, compose, fleet) in [
        ("[workspace]\nmain = lead\n", "off default", "off default"),
        ("[features]\nfleet = on\n", "off default", "on config"),
        (
            "[features]\nfleet = off\ncompose = \"on\"\n",
            "on config",
            "off config",
        ),
        (
            "[features]\n  fleet=on # a trial\n",
            "off default",
            "on config",
        ),
        // No switch: a comment, another section, the text of a prompt.
        ("# [features]\n# fleet = on\n", "off default", "off default"),
        ("[workspace]\nfleet = on\n", "off default", "off default"),
        (
            "[prompt]\ninstructions = \"\"\"\n[features]\nfleet = on\n\"\"\"\n",
            "off default",
            "off default",
        ),
        // Only exact lowercase counts. The source of an unusable value is not ruled.
        ("[features]\nfleet = ON\ncompose = true\n", "off", "off"),
    ] {
        rig.write(config);
        judge(config, compose, fleet);
        assert_eq!(rig.text(), config, "a listing wrote");
    }
    assert!(wrong.is_empty(), "wrong listings: {wrong:#?}");
    assert!(!created, "a listing created the config");
}

/// The owner's ruling of 30 December 2026: `lean` alone is on when the config says nothing of it.
#[test]
fn lean_alone_is_on_when_the_config_names_no_value() {
    let rig = Switches::new("default", None);
    let mut wrong = Vec::new();
    for config in [
        None,
        Some("[workspace]\nmain = lead\n"),
        Some("[features]\nwarp = on\n"),
    ] {
        if let Some(text) = config {
            rig.write(text);
        }
        let answer = rig.run(&["features"]);
        for name in KEPT {
            let value = if name == "lean" { "on" } else { "off" };
            let listed = row(&answer, name);
            if listed != format!("{value} default") {
                wrong.push(format!("{config:?}: {name} {listed}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong defaults: {wrong:#?}");
}

/// One row brings the old texts back, and the answer says that the switch was on.
#[test]
fn lean_is_switched_off_by_one_row_over_its_default() {
    let before = "[features]\nfleet = on\n";
    let rig = Switches::new("lean-off", Some(before));
    let (code, stdout, stderr) = rig.run(&["features", "lean", "off"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(in_order(&stdout, &["lean", "on", "off"]), "{stdout}");
    assert_eq!(added(before, &rig.text()), Some(vec!["lean = off"]));
    assert_eq!(row(&rig.run(&["features"]), "lean"), "off config");
}

/// An unusable value counts as absent. So `lean` stays on, and one line names the value.
#[test]
fn an_unusable_lean_value_leaves_the_default_and_is_named_once() {
    let rig = Switches::new("lean-typo", Some("[features]\nlean = OFF\n"));
    let answer = rig.run(&["features"]);
    assert_eq!(row(&answer, "lean"), "on default");
    assert_eq!(naming(&answer, "OFF").len(), 1, "{answer:?}");
}

/// Four switches and a repeated one within a second end at the first byte again. The link holds
/// the first file: it keeps its bytes only when a switch replaces the config and never writes
/// into it.
#[test]
fn a_switch_changes_one_value_and_keeps_every_other_byte() {
    let rig = Switches::new("set", Some(EDITED));
    let private = std::fs::Permissions::from_mode(0o640);
    std::fs::set_permissions(rig.config(), private).expect("a mode of its own");
    let link = rig.scratch.join("first");
    std::fs::hard_link(rig.config(), &link).expect("a second name for the first file");

    let fleet_on = EDITED.replacen("=   off   #", "=   on   #", 1);
    let both_on = fleet_on.replacen("compose=off", "compose=on", 1);
    let compose_on = EDITED.replacen("compose=off", "compose=on", 1);
    for (name, was, value, expected) in [
        ("fleet", "off", "on", fleet_on.as_str()),
        ("compose", "off", "on", both_on.as_str()),
        ("compose", "on", "on", both_on.as_str()),
        ("fleet", "on", "off", compose_on.as_str()),
        ("compose", "on", "off", EDITED),
    ] {
        let (code, stdout, stderr) = rig.run(&["features", name, value]);
        assert_eq!(code, Some(0), "{name} {value}: {stdout}{stderr}");
        if was != value {
            assert!(
                in_order(&stdout, &[name, was, value]),
                "{name} went from {was} to {value}: {stdout}"
            );
        }
        assert_eq!(rig.text(), expected, "{name} {value}");
        assert_eq!(
            std::fs::read_to_string(&link).expect("the first file"),
            EDITED,
            "{name} {value} wrote into the file instead of replacing it"
        );
    }
    let permissions = std::fs::metadata(rig.config())
        .expect("the config")
        .permissions();
    assert_eq!(permissions.mode() & 0o7777, 0o640, "the config's own mode");
    assert_eq!(
        rig.leftovers(),
        Vec::<String>::new(),
        "a switch left a copy"
    );
}

/// A switch without a row adds the row to its section, and the section when there is none. The
/// first config is the one `ae init` writes, where the section is a comment.
#[test]
fn a_switch_without_a_row_adds_it_and_keeps_every_line() {
    let rig = Switches::new("add", None);
    let section = &["[features]", "fleet = on"][..];
    let alone = &["fleet = on"][..];
    let mut wrong = Vec::new();
    for (config, lines, compose) in [
        (
            include_str!("initrender/none.config"),
            section,
            "off default",
        ),
        ("", section, "off default"),
        ("[workspace]\nmain = lead", section, "off default"),
        (
            "[prompt]\ninstructions = \"\"\"\n[features]\nfleet = off\n\"\"\"\n",
            section,
            "off default",
        ),
        (
            "[features]\ncompose = on\n[workspace]\nmain = lead\n",
            alone,
            "on config",
        ),
        (
            "[features]\r\ncompose = on\r\n\r\n[workspace]\r\nmain = lead\r\n",
            alone,
            "on config",
        ),
        ("[workspace]\nmain = lead\n[features]", alone, "off default"),
    ] {
        rig.write(config);
        let answer = rig.run(&["features", "fleet", "on"]);
        let told = answer.0 == Some(0) && in_order(&answer.1, &["fleet", "off", "on"]);
        let text = rig.text();
        let listed = rig.listed();
        if !told
            || added(config, &text).as_deref() != Some(lines)
            || listed != [compose, "on config"]
        {
            wrong.push(format!(
                "{config:?}: {answer:?}, then {text:?}, listed {listed:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "wrong switches: {wrong:#?}");
}

/// The names are the release's and not the config's: a `warp` row makes no `warp` switch.
#[test]
fn a_switch_refuses_an_unknown_name_or_value_and_writes_nothing() {
    let config = "[features]\nwarp = on\nfleet = off\n";
    let rig = Switches::new("refuse", Some(config));
    for args in [&["warp", "on"][..], &["warp", "off"], &["warp"]] {
        let (code, stdout, stderr) = rig.run(&[&["features"][..], args].concat());
        assert!(matches!(code, Some(1 | 2)), "{args:?}: {stdout}{stderr}");
        let said = words(&stderr);
        assert!(
            said.contains(&"compose") && said.contains(&"fleet"),
            "{args:?} is refused with the list of names: {stderr}"
        );
    }
    for args in [
        &["fleet", "ON"][..],
        &["fleet", "true"],
        &["fleet", ""],
        &["fleet", "on", "now"],
    ] {
        let (code, stdout, stderr) = rig.run(&[&["features"][..], args].concat());
        assert!(matches!(code, Some(1 | 2)), "{args:?}: {stdout}{stderr}");
    }
    assert_eq!(rig.text(), config, "a refusal wrote");
    assert_eq!(rig.leftovers(), Vec::<String>::new(), "a refusal wrote");
}

#[test]
fn without_a_config_the_defaults_are_listed_and_a_switch_points_to_ae_init() {
    let rig = Switches::new("bare", None);
    assert_eq!(rig.listed(), ["off default", "off default"]);
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert!(matches!(code, Some(1 | 2)), "{stdout}{stderr}");
    assert!(stderr.contains("ae init"), "{stderr}");
    assert!(!rig.config().exists(), "a refused switch made a config");
}

/// A config kept elsewhere and linked into place is read like any other. The config writer never
/// writes through a link, and a switch must not put a file of its own in the link's place.
#[test]
fn a_linked_config_is_read_and_a_switch_leaves_the_link_and_its_file_alone() {
    let rig = Switches::new("link", None);
    let config = "[features]\ncompose = on\n";
    let target = rig.scratch.join("elsewhere");
    std::fs::write(&target, config).expect("a config kept elsewhere");
    std::os::unix::fs::symlink(&target, rig.config()).expect("a linked config");
    assert_eq!(rig.listed(), ["on config", "off default"]);
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert!(matches!(code, Some(1 | 2)), "{stdout}{stderr}");
    let metadata = std::fs::symlink_metadata(rig.config()).expect("the link");
    let linked = metadata.file_type().is_symlink();
    assert!(linked, "a switch replaced the link");
    assert_eq!(
        std::fs::read_to_string(&target).expect("the linked file"),
        config
    );
}

#[test]
fn an_unknown_name_in_the_config_is_one_warning_in_doctor_and_in_the_list() {
    let rig = Switches::new("unknown", None);
    let known = format!("{LAUNCHABLE}[features]\nfleet = on\n");
    let (exit, before) = rig.doctor(LAUNCHABLE);
    let (same, clean) = rig.doctor(&known);
    assert_eq!(
        (same, clean.len()),
        (exit, before.len()),
        "CONTROL: a known name is no finding: {clean:?}"
    );

    let (same, warned) = rig.doctor(&format!("{known}warp = on\n"));
    assert_eq!(same, exit, "an unknown name is no failure: {warned:?}");
    assert_eq!(warned.len(), before.len() + 1, "one warning: {warned:?}");
    let named = warned.iter().filter(|line| line.contains("warp"));
    assert_eq!(named.count(), 1, "it names the row: {warned:?}");
    let answer = rig.run(&["features"]);
    assert_eq!(naming(&answer, "warp").len(), 1, "one line: {answer:?}");
    assert_eq!(rig.listed(), ["off default", "on config"]);
}

#[test]
fn a_project_config_switches_nothing_and_doctor_says_that_it_is_ignored() {
    let rig = Switches::new("project", Some(LAUNCHABLE));
    let local = rig.scratch.join("work/.ae/config");
    let project = "[features]\nfleet = on\n";
    std::fs::write(&local, project).expect("a project config");
    assert_eq!(rig.listed(), ["off default", "off default"]);

    let report = rig.run(&["doctor"]);
    let ignored = naming(&report, "[features] in ");
    assert_eq!(ignored.len(), 1, "doctor says it once: {report:?}");
    assert!(
        ignored[0].starts_with("WARN")
            && ignored[0].contains("/work/.ae/config is ignored: only the global config"),
        "the words of every global-only section: {ignored:?}"
    );

    // Typed in the project, a switch reads and writes the global config.
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(in_order(&stdout, &["fleet", "off", "on"]), "{stdout}");
    assert_eq!(rig.listed(), ["off default", "on config"]);
    assert_eq!(
        std::fs::read_to_string(&local).expect("the project config"),
        project
    );
}

/// CONTROL, green with and without the command: no `[features]` row stops a launch. A start says
/// nothing of an old `store` row, leaves the config alone and makes no shared file.
#[test]
fn a_launch_starts_whatever_the_features_section_holds() {
    let config = format!("{LAUNCHABLE}[features]\nwarp = on\nfleet = ON\nstore = on\n");
    let rig = Switches::new("launch", Some(&config));
    std::fs::write(
        rig.scratch.join("work/.ae/config"),
        "[features]\nfleet = on\nwarp = 7\nstore = off\n",
    )
    .expect("a project config");
    let answer = rig.run_with(
        &["plain", "--no-attach"],
        &[
            ("TMUX_TMPDIR", rig.scratch.path().to_owned()),
            ("AE_TMUX_SERVER", rig.scratch.join("tmux.sock")),
        ],
    );
    assert_eq!(retirements(&answer), Vec::<&str>::new(), "{answer:?}");
    let (code, stdout, stderr) = answer;
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("Session 'plain' started"), "{stdout}");
    assert_eq!(rig.text(), config, "a start wrote the config");
    let shared = rig.scratch.join("state/sessions/plain/shared.db");
    assert!(!shared.exists(), "a start made the shared file");
}

/// `features` is a command word and so no session name. The names it switches are no commands.
#[test]
fn features_is_the_one_new_command_word() {
    let verbs = ae::entry::ROUTED_VERBS;
    assert!(verbs.contains(&"features"), "{verbs:?}");
    assert!(
        !verbs.contains(&"compose"), // `fleet` may be a command
        "{verbs:?}"
    );
}

#[test]
fn the_template_and_the_docs_name_the_switches() {
    let sample = include_str!("../../config.sample");
    assert!(
        sample.contains(&format!("\n# chat = on\n{TEMPLATE_BLOCK}\n[prompt]\n")),
        "config.sample lacks the block between [workspace] and [prompt]"
    );
    let commands = include_str!("../../docs/reference/commands.md");
    assert!(
        commands
            .lines()
            .any(|line| line.starts_with("## `ae features")),
        "commands.md lacks its `ae features` section"
    );
    let guide = include_str!("../../docs/getting-started/config.md");
    assert!(
        guide.contains("[features]") && guide.contains("ae features"),
        "config.md does not explain the section"
    );
}

/// Anything but an exact `on` or `off` counts as absent, which is off for `fleet`, and it is named
/// like an unknown name. Without a word about it, a typo looks like a switch that does not work.
#[test]
fn a_value_that_is_neither_on_nor_off_is_off_and_is_named_in_doctor_and_in_the_list() {
    let rig = Switches::new("typo", None);
    let good = format!("{LAUNCHABLE}[features]\nfleet = on\n");
    let (exit, before) = rig.doctor(&good);
    for value in ["ON", "true"] {
        let is_about = |line: &str| {
            let said = words(line);
            said.contains(&"fleet") && said.contains(&value)
        };
        let typo = good.replacen("fleet = on", &format!("fleet = {value}"), 1);
        let (same, warned) = rig.doctor(&typo);
        assert_eq!(same, exit, "{value} is no failure: {warned:?}");
        assert_eq!(warned.len(), before.len() + 1, "one warning: {warned:?}");
        let named = warned.iter().filter(|line| is_about(line));
        assert_eq!(named.count(), 1, "it names the row: {warned:?}");
        let (_, stdout, stderr) = rig.run(&["features"]);
        let named = stdout
            .lines()
            .chain(stderr.lines())
            .filter(|line| is_about(line));
        assert_eq!(named.count(), 1, "one line for {value}: {stdout}{stderr}");
        let [_, fleet] = rig.listed();
        assert!(fleet.starts_with("off "), "{value} is off: {fleet}");
    }
}

/// Telegram and Teams rewrite the same file under this lock. The other writer holds it until the
/// first switch has ended, so no outcome depends on timing. A switch that waits gives up in the
/// end, as every config writer does, and the repeated one keeps both changes.
#[test]
fn a_switch_stays_out_of_the_turn_of_another_config_writer_and_no_change_is_lost() {
    let before = "[telegram]\nenabled = false\n[features]\nfleet = off\n";
    let rig = Switches::new("lock", Some(before));
    let lock = rig.scratch.join("state/.config.write.lock");
    let turn = ae::store::lock(&lock, std::time::Duration::ZERO).expect("the other writer's turn");
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert_eq!(rig.text(), before, "a switch wrote: {stdout}{stderr}");
    assert!(matches!(code, Some(1 | 2)), "{stdout}{stderr}");

    let theirs = before.replacen("enabled = false", "enabled = true", 1);
    rig.write(&theirs);
    drop(turn);
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let both = theirs.replacen("fleet = off", "fleet = on", 1);
    assert_eq!(rig.text(), both, "a change is lost");
}

#[test]
fn a_switch_reports_only_the_bad_values_that_remain_after_the_edit() {
    let rig = Switches::new("repair", Some("[features]\nfleet = ON\ncompose = true\n"));
    let (code, stdout, stderr) = rig.run(&["features", "fleet", "on"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(in_order(&stdout, &["fleet", "off", "on"]), "{stdout}");
    assert_eq!(rig.text(), "[features]\nfleet = on\ncompose = true\n");
    let output = format!("{stdout}\n{stderr}");
    assert!(!words(&output).contains(&"ON"), "{output}");
    assert!(in_order(&output, &["compose", "true"]), "{output}");
}

/// The slim starts have a switch like every other new behaviour: off until the owner says on.
#[test]
fn slim_is_listed_as_off_and_switched_like_the_others() {
    let before = "[features]\nfleet = on\n";
    let rig = Switches::new("thin", Some(before));
    assert_eq!(row(&rig.run(&["features"]), "slim"), "off default");
    let (code, stdout, stderr) = rig.run(&["features", "slim", "on"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert_eq!(row(&rig.run(&["features"]), "slim"), "on config");
    assert_eq!(added(before, &rig.text()), Some(vec!["slim = on"]));
}

/// Whatever the old row holds, the list and the doctor say once that `store` is retired.
#[test]
fn an_old_store_row_is_one_retirement_line_in_the_list_and_in_doctor() {
    for (tag, rows) in [
        ("old-on", "store = on\n"),
        ("old-off", "store = off\n"),
        ("old-upper", "store = ON\n"),
        ("old-word", "store = maybe\n"),
        ("old-twice", "store = on\nstore = off\n"),
    ] {
        let config = format!("{LAUNCHABLE}[features]\n{rows}");
        let rig = Switches::new(tag, Some(&config));
        let answer = rig.run(&["features"]);
        let listed = answer
            .1
            .lines()
            .filter_map(|line| words(line).first().copied());
        let listed: Vec<&str> = listed.collect();
        assert_eq!((answer.0, listed), (Some(0), KEPT.to_vec()), "{answer:?}");
        let said = retirements(&answer);
        assert_eq!(said.len(), 1, "{rows:?}: {answer:?}");
        assert!(plain(said[0]), "{rows:?}: {said:?}");
        assert_eq!(naming(&answer, "store"), said, "{rows:?}");

        let (exit, before) = rig.doctor(LAUNCHABLE);
        let (same, warned) = rig.doctor(&config);
        assert_eq!(
            (same, warned.len()),
            (exit, before.len() + 1),
            "{rows:?}: {warned:?}"
        );
        let report = rig.run(&["doctor"]);
        let said = retirements(&report);
        assert_eq!(said.len(), 1, "{rows:?}: {report:?}");
        assert!(said[0].starts_with("WARN") && plain(said[0]), "{said:?}");
        assert_eq!(rig.text(), config, "{rows:?}: the old row stays");
    }
}

/// A project config switches nothing, so its `store` row gets the line of every ignored section
/// and no retirement. Beside a global `store` row, every other warning stays as it is.
#[test]
fn only_the_global_store_row_is_retired_and_the_other_warnings_stay() {
    let rig = Switches::new("layers", None);
    let local = rig.scratch.join("work/.ae/config");
    // A project config is a `local-config` warning by itself, so the control already holds one.
    std::fs::write(&local, "# no switches\n").expect("a project config");
    let (exit, before) = rig.doctor(LAUNCHABLE);
    std::fs::write(&local, "[features]\nstore = on\n").expect("a project config");

    let (same, warned) = rig.doctor(LAUNCHABLE);
    assert_eq!((same, warned.len()), (exit, before.len() + 1), "{warned:?}");
    for answer in [rig.run(&["features"]), rig.run(&["doctor"])] {
        assert_eq!(naming(&answer, "[features] in ").len(), 1, "{answer:?}");
        assert_eq!(retirements(&answer), Vec::<&str>::new(), "{answer:?}");
        assert!(
            naming(&answer, "unknown [features]").is_empty(),
            "{answer:?}"
        );
    }

    let both = format!("{LAUNCHABLE}[features]\nstore = on\nwarp = on\nfleet = ON\n");
    let (same, warned) = rig.doctor(&both);
    assert_eq!((same, warned.len()), (exit, before.len() + 4), "{warned:?}");
    let list = rig.run(&["features"]);
    assert_eq!(list.2.lines().count(), 4, "{list:?}");
    for answer in [list, rig.run(&["doctor"])] {
        let lines = [
            retirements(&answer).len(),
            naming(&answer, "[features] in ").len(),
            naming(&answer, "warp").len(),
            naming(&answer, "\"ON\"").len(),
        ];
        assert_eq!(lines, [1; 4], "{answer:?}");
    }
}

/// `store` is no name any more: neither a switch nor the usage brings it back.
#[test]
fn store_is_no_name_of_ae_features_any_more() {
    let names = format!("Names: {}", KEPT.join(", "));
    let help = Switches::new("help", None).run(&["features", "--help"]);
    assert!(
        help.0 == Some(0) && help.1.lines().any(|line| line == names),
        "{help:?}"
    );
    for (tag, config) in [
        ("gone-none", "[workspace]\nmain = lead\n"),
        ("gone-on", "[features]\nstore = on\n"),
        ("gone-off", "[features]\nstore = off\n"),
    ] {
        let rig = Switches::new(tag, Some(config));
        for args in [&["store", "on"][..], &["store", "off"], &["store"]] {
            let (code, stdout, stderr) = rig.run(&[&["features"][..], args].concat());
            assert_eq!(code, Some(2), "{args:?}: {stdout}{stderr}");
            let listed = stderr.lines().any(|line| line.ends_with(&names));
            assert!(listed, "{args:?}: {stderr}");
        }
        assert_eq!(rig.text(), config, "a refusal wrote");
        assert_eq!(rig.leftovers(), Vec::<String>::new(), "a refusal wrote");
    }
}

/// A switch of another name keeps the old row byte for byte and says once that it is retired.
#[test]
fn a_switch_beside_an_old_store_row_keeps_it_and_says_once_that_it_is_retired() {
    let config = "[features]\nstore = on   # mine\nfleet = off\n";
    let rig = Switches::new("beside", Some(config));
    let fleet_on = config.replacen("fleet = off", "fleet = on", 1);
    for (value, expected) in [("on", fleet_on.as_str()), ("off", config)] {
        let answer = rig.run(&["features", "fleet", value]);
        assert_eq!(answer.0, Some(0), "{answer:?}");
        assert_eq!(rig.text(), expected, "fleet {value}");
        let said = retirements(&answer);
        assert_eq!(said.len(), 1, "{answer:?}");
        assert_eq!(naming(&answer, "store"), said, "{answer:?}");
    }
}

/// A damaged state of the instance cards is one line in the doctor while the switch is on, and
/// nothing without it. The doctor reads the saved state only and never starts the program.
#[test]
fn cards_list_doctor_names_a_damaged_state_only_when_on_and_asks_nobody() {
    let rig = Switches::new("cards", None);
    let (state, program) = (rig.scratch.join("state/cards"), rig.scratch.join("gh"));
    let script = "#!/bin/sh\n: > \"${0%/*}/called\"\n";
    for (path, text, mode) in [
        (state.join("state"), "broken", 0o600),
        (program.clone(), script, 0o700),
    ] {
        let folder = path.parent().map(std::fs::create_dir_all);
        assert!(matches!(folder, Some(Ok(()))), "{folder:?}");
        std::fs::write(&path, text).expect("a planted file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("its rights");
    }
    let config = |switch: &str| {
        format!(
            "{LAUNCHABLE}[features]\ncards = {switch}\n[cards]\nname = alpha\n\
             repo = example-owner/example-cards\ninstances = alpha:12, beta:13\n\
             awake = 08:00-20:00\ngh = {}\n",
            program.display()
        )
    };
    let (exit, off) = rig.doctor(&config("off"));
    let (same, on) = rig.doctor(&config("on"));
    let line = format!(
        "WARN  {:<14} the file cards/state is damaged; cards stop until you move it away",
        "cards"
    );
    let new: Vec<&String> = on.iter().filter(|line| !off.contains(line)).collect();
    assert_eq!((same, new, on.len()), (exit, vec![&line], off.len() + 1));
    let called = rig.scratch.join("called").exists();
    assert!(!called, "the doctor started the program");
}

/// An enabled but idle installation needs a local clock source.
#[test]
fn cards_alone_doctor_names_the_boundary_without_a_session_or_bridge() {
    let rig = Switches::new("cardquiet", None);
    let config = format!(
        "{LAUNCHABLE}[features]\ncards = on\n[cards]\nname = alpha\n\
         repo = example-owner/example-cards\ninstances = alpha:12, beta:13\n\
         awake = 08:00-20:00\ngh = /nonexistent/gh\n"
    );
    let (_, lines) = rig.doctor(&config);
    assert!(
        lines.iter().any(|line| line.contains(" cards ")
            && line.contains("no running publisher found: start a session watchdog or a bridge")),
        "{lines:?}"
    );
    assert!(!rig.scratch.join("state/cards").exists());
}

/// Kills a doctor that never warns of an old own card, always warns, or trusts the last turn.
#[test]
fn cards_text_doctor_warns_when_the_own_card_is_old() {
    let rig = Switches::new("age", None);
    let folder = rig.scratch.join("state/cards");
    let state = folder.join("state");
    std::fs::create_dir_all(&folder).expect("the folder");
    std::fs::write(&state, "").expect("the state");
    for (path, mode) in [(&folder, 0o700), (&state, 0o600)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("rights");
    }
    let config = format!(
        "{LAUNCHABLE}[features]\ncards = on\n[cards]\nname = alpha\n\
         repo = example-owner/example-cards\ninstances = alpha:12, beta:13\n\
         awake = 08:00-20:00\ngh = /nonexistent/gh\n"
    );
    let now = ae::time::Timestamp::now().epoch();
    for (age, old) in [(1_200, true), (600, false)] {
        let (seen, at) = (now - age, ae::time::Timestamp::from_epoch(now - age));
        let text = format!(
            "repo: example-owner/example-cards\nname: alpha:12\nrev: 42\nlast: {now}\nnote: \n\n\
             seen: {seen} 12\ncard v1\nname: alpha\nrev: 42\nat: {at}\nversion: 2027.1.4\n\
             awake: 08:00-20:00\ndecisions: 0\nneeds: 0"
        );
        std::fs::write(&state, text).expect("the state");
        let (_, mut lines) = rig.doctor(&config);
        lines.retain(|line| line.contains(" cards "));
        let late = lines.concat().contains(" no new own card since ");
        assert_eq!((lines.len(), late), (usize::from(old), old), "{lines:?}");
    }
}
