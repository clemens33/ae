//! P1 acceptance. Drive the installed command shape through the real checkout binary.
//! Oracle: the profile picture plan rev 4 and the lead's P1 rulings.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns the private fixture and needs its real file and process effects"
)]

use std::fs;
use std::path::Path;

use super::cli::{OwnedScratch, Runner, ae};

mod catalog;
mod custody;
mod notes;

const PICTURE: &[&str] = &["profiles", "picture"];
const BASIC: &str = "[profiles]\nplain = codex -m gpt-6.2-sol -c model_reasoning_effort=high\n";

struct Rig(OwnedScratch);

impl Rig {
    fn new(tag: &str) -> Self {
        Self(OwnedScratch::root("pp", tag))
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(path, bytes).expect("fixture file");
    }

    fn config(&self, text: &str) {
        self.write("config", text);
    }

    fn command(&self) -> Runner {
        let root = self.root();
        let mut command = ae();
        command
            .env("HOME", root)
            .env("AE_HOME", root.join("state"))
            .env("CONFIG_FILE", root.join("config"))
            .current_dir(root);
        command
    }

    fn run(&self, argv: &[&str]) -> Reply {
        capture(&mut self.command(), argv)
    }

    fn picture(&self) -> Reply {
        self.run(PICTURE).picture()
    }
}

fn capture(command: &mut Runner, argv: &[&str]) -> Reply {
    let output = command.args(argv).output().expect("run the ae binary");
    Reply {
        status: output.status.code(),
        out: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
        err: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Reply {
    status: Option<i32>,
    out: String,
    err: String,
}

impl Reply {
    #[track_caller]
    fn picture(self) -> Self {
        assert_eq!(self.status, Some(0), "picture must succeed: {self:?}");
        assert!(
            self.out
                .lines()
                .any(|line| line.to_ascii_lowercase().contains("advice only")),
            "picture must state its advice-only boundary: {self:?}"
        );
        self
    }

    fn messages(&self) -> impl Iterator<Item = &str> {
        self.out.lines().chain(self.err.lines())
    }

    #[track_caller]
    fn block(&self, profile: &str) -> Block<'_> {
        let header = |line: &str| {
            !line.starts_with(char::is_whitespace)
                && line.split_whitespace().next() == Some(profile)
        };
        let mut lines = self.out.lines();
        let found = lines
            .by_ref()
            .find(|line| header(line))
            .unwrap_or_else(|| panic!("no {profile} row: {self:?}"));
        let details = lines
            .take_while(|line| line.starts_with(char::is_whitespace) || line.is_empty())
            .filter(|line| !line.is_empty())
            .map(str::trim)
            .collect();
        assert!(
            self.out.lines().filter(|line| header(line)).count() == 1,
            "picture repeats {profile}: {self:?}"
        );
        Block {
            header: found,
            details,
        }
    }
}

#[derive(Debug)]
struct Block<'a> {
    header: &'a str,
    details: Vec<&'a str>,
}

impl Block<'_> {
    fn facts(&self) -> impl Iterator<Item = &str> {
        self.details.iter().flat_map(|line| line.split("; "))
    }

    #[track_caller]
    fn detail(&self, text: &str) {
        assert!(
            self.details.contains(&text) || self.facts().any(|fact| fact == text),
            "expected detail {text:?}: {self:#?}"
        );
    }

    #[track_caller]
    fn has(&self, text: &str) {
        assert!(
            self.details.iter().any(|line| line.contains(text)),
            "expected {text:?}: {self:#?}"
        );
    }
}

#[test]
fn picture_works_from_profiles_alone_and_keeps_legacy_no_role_refusal() {
    let rig = Rig::new("basic");
    rig.config(BASIC);
    let reply = rig.picture();
    let plain = reply.block("plain");
    assert!(plain.header.contains("gpt-6.2-sol high"), "{plain:?}");
    plain.detail("good for: no statement");
    plain.detail("speed: no source");
    assert!(reply.err.is_empty(), "{reply:?}");

    let legacy = rig.run(&["profiles", "--for", "build"]);
    assert_eq!(legacy.status, Some(2), "{legacy:?}");
    assert!(legacy.err.contains("no role 'build'"), "{legacy:?}");
    assert!(
        !legacy.out.to_ascii_lowercase().contains("profile picture"),
        "{legacy:?}"
    );
}

#[test]
fn a_missing_or_empty_global_config_has_a_successful_empty_picture() {
    let rig = Rig::new("empty");
    let missing = rig.picture();
    assert!(!rig.root().join("config").exists(), "{missing:?}");
    rig.config("");
    let empty = rig.picture();
    assert_eq!(missing, empty);
    assert!(
        empty
            .out
            .lines()
            .any(|line| line.to_ascii_lowercase().contains("no configured profiles")),
        "{empty:?}"
    );
    assert!(empty.err.is_empty(), "{empty:?}");
}

#[test]
fn a_present_but_unreadable_or_invalid_global_config_is_an_error() {
    let rig = Rig::new("read");
    fs::create_dir(rig.root().join("config")).expect("directory in place of file");
    let unreadable = rig.run(PICTURE);
    assert_eq!(unreadable.status, Some(1), "{unreadable:?}");
    assert!(unreadable.out.is_empty(), "{unreadable:?}");
    assert!(unreadable.err.contains("config"), "{unreadable:?}");

    fs::remove_dir(rig.root().join("config")).expect("remove fixture directory");
    rig.config("[profiles]\nplain = codex\nplain = claude\n");
    let invalid = rig.run(PICTURE);
    assert_eq!(invalid.status, Some(1), "{invalid:?}");
    assert!(invalid.out.is_empty(), "{invalid:?}");
    assert!(invalid.err.contains("plain"), "{invalid:?}");
}

#[test]
fn picture_help_and_usage_are_available_without_reading_the_config() {
    let rig = Rig::new("usage");
    rig.config("[profiles]\nplain = codex\nplain = claude\n");
    let help = rig.run(&["profiles", "picture", "--help"]);
    assert_eq!(help.status, Some(0), "{help:?}");
    assert!(help.out.contains("ae profiles picture"), "{help:?}");
    assert!(help.out.contains("--for"), "{help:?}");
    assert!(help.err.is_empty(), "{help:?}");

    let top = rig.run(&["--help"]);
    assert_eq!(top.status, Some(0), "{top:?}");
    assert!(top.out.contains("ae profiles picture"), "{top:?}");
    for tail in [
        &["--for"][..],
        &["--for", "Bad Role"],
        &["--for", "build", "--for", "judge"],
        &["--session", "anything"],
        &["--all"],
        &["extra"],
    ] {
        let argv = [PICTURE, tail].concat();
        let usage = rig.run(&argv);
        assert_eq!(usage.status, Some(2), "{argv:?}: {usage:?}");
        assert!(usage.out.is_empty(), "{argv:?}: {usage:?}");
        assert!(
            usage.err.contains("ae profiles picture") && !usage.err.contains("plain"),
            "picture usage before a bad config: {argv:?}: {usage:?}"
        );
    }

    let bare = rig.run(&["profiles"]);
    assert_eq!(bare.status, Some(2), "{bare:?}");
    assert!(bare.err.to_ascii_lowercase().contains("usage"), "{bare:?}");
}
