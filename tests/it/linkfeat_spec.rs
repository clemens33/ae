//! Ghostty hyperlinks on an ae-owned tmux server.
//!
//! Behaviour only. A selected server's binding list carries one op whose
//! argv contains the entry `xterm-ghostty:hyperlinks` as its own word; that
//! pin lives beside `status_bindings_argv`. Here the checkout binary's launch
//! is what adds the row: exact complete-line equality, so a pretend row and
//! `xterm-ghostty:RGB:hyperlinks` do not count as present. A second launch
//! does not add another. `ae doctor` warns about a missing row and says that a
//! server has it once the launch has added it. Both reports tell a client that
//! was attached before to detach and reattach: tmux grants a feature at attach,
//! and doctor reads the server, never a client or a terminal. `theme = off` is
//! in the config because the assert is input capability, not look.

#![allow(
    clippy::disallowed_methods,
    reason = "the fixture builds a scratch home and reads the report and the option back"
)]

use std::path::{Path, PathBuf};

use super::cli::{OwnedScratch, ae};
use super::phase2::run_tmux;

const ENTRY: &str = "xterm-ghostty:hyperlinks";
const MISSING: &str = "terminal-features missing xterm-ghostty:hyperlinks";
const REASSERT: &str = "reassert with 'ae <session>' or 'ae upgrade'";
const DECOYS: [&str; 2] = [
    "pretend-xterm-ghostty:hyperlinks",
    "xterm-ghostty:RGB:hyperlinks",
];
const SESSION: &str = "lfonce";

const CONFIG: &str = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n\
     [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\ntheme = off\nchat = off\n";

struct Rig {
    scratch: OwnedScratch,
    sock: PathBuf,
    home: PathBuf,
    project: PathBuf,
    config: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("lf", tag);
        let home = scratch.join("aehome");
        let project = scratch.join("project");
        assert!(std::fs::create_dir_all(&project).is_ok(), "a project dir");
        let config = scratch.join("config");
        assert!(std::fs::write(&config, CONFIG).is_ok(), "a config");
        let sock = scratch.join("sock");
        scratch.add_tmux_server(sock.clone());
        Self {
            scratch,
            sock,
            home,
            project,
            config,
        }
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(self.sock.clone()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch)
    }

    fn start(&self) {
        let (ok, out) = self.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "holder",
            "-x",
            "80",
            "-y",
            "24",
        ]);
        assert!(ok, "server did not start: {out}");
    }

    fn seed(&self, value: &str) {
        let (ok, out) = self.tmux(&["set-option", "-sa", "terminal-features", value]);
        assert!(ok, "seed {value}: {out}");
    }

    fn values(&self) -> Vec<String> {
        let (ok, out) = self.tmux(&["show-options", "-s", "-v", "terminal-features"]);
        assert!(ok, "show-options: {out}");
        out.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn launch(&self) -> (Option<i32>, String, String) {
        let out = ae()
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", self.scratch.path())
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("AE_HOME", &self.home)
            .env("CONFIG_FILE", &self.config)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &self.sock)
            .env("AE_NO_AUTOSTART", "1")
            .current_dir(&self.project)
            .args([SESSION, "--no-attach"])
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn doctor(&self) -> (Option<i32>, String, String) {
        let config = self.config.display().to_string();
        let out = ae()
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", self.scratch.path())
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("AE_HOME", &self.home)
            .env("CONFIG_FILE", &self.config)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &self.sock)
            .args(["doctor", "--global", &config])
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

fn exact_count(values: &[String]) -> usize {
    values.iter().filter(|line| line.as_str() == ENTRY).count()
}

#[test]
fn a_launch_adds_ghostty_hyperlinks_once_and_a_decoy_row_does_not_count() {
    let rig = Rig::new("once");
    rig.start();
    rig.seed("user-terminal:RGB");
    rig.seed("pretend-xterm-ghostty:hyperlinks");
    rig.seed("xterm-ghostty:RGB:hyperlinks");
    assert_eq!(exact_count(&rig.values()), 0, "setup adds no exact row");
    let first = rig.launch();
    assert_eq!(first.0, Some(0), "launch: {first:?}");
    let once = rig.values();
    assert_eq!(
        exact_count(&once),
        1,
        "one exact row after launch: {once:?}"
    );
    assert!(
        once.iter().any(|line| line == "user-terminal:RGB"),
        "{once:?}"
    );
    assert!(
        once.iter()
            .any(|line| line == "pretend-xterm-ghostty:hyperlinks"),
        "{once:?}"
    );
    assert!(
        once.iter()
            .any(|line| line == "xterm-ghostty:RGB:hyperlinks"),
        "{once:?}"
    );
    let second = rig.launch();
    assert_eq!(second.0, Some(0), "second launch: {second:?}");
    assert_eq!(
        exact_count(&rig.values()),
        1,
        "a second assert must not append"
    );
}

#[test]
fn doctor_names_a_missing_ghostty_hyperlinks_entry_until_launch() {
    let rig = Rig::new("doc");
    rig.start();
    rig.seed("pretend-xterm-ghostty:hyperlinks");
    rig.seed("xterm-ghostty:RGB:hyperlinks");
    let (before_code, before, before_err) = rig.doctor();
    assert!(
        before.contains(MISSING),
        "doctor before launch ({before_code:?}): {before}\n{before_err}"
    );
    let launched = rig.launch();
    assert_eq!(launched.0, Some(0), "launch: {launched:?}");
    let (_after_code, after, after_err) = rig.doctor();
    assert!(
        !after.contains(MISSING),
        "doctor after launch still names a missing row: {after}\n{after_err}"
    );
}

#[test]
fn the_docs_name_ghostty_hyperlinks_on_ae_servers_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |rel: &str| {
        std::fs::read_to_string(root.join(rel)).unwrap_or_else(|err| panic!("{rel}: {err}"))
    };
    for rel in ["docs/app.md", "docs/chat.md"] {
        let text = read(rel);
        assert!(text.contains(ENTRY), "{rel} names the Ghostty entry");
        assert!(
            !text.contains("ae never writes the option"),
            "{rel} still says ae never writes terminal-features"
        );
    }
    let agents = read("AGENTS.md");
    assert!(agents.contains(ENTRY), "AGENTS.md names the Ghostty entry");
    assert!(
        agents.contains("the user's tmux is untouched"),
        "ae's own server is still the boundary"
    );
    let theme = read("src/l2_model/theme.rs");
    assert!(theme.contains(ENTRY), "theme.rs names the Ghostty entry");
    assert!(
        !theme.contains("is never touched"),
        "theme.rs still says terminal-features is never touched"
    );
    assert!(
        read("docs/internals/theme.md").contains(ENTRY),
        "docs/internals/theme.md names the Ghostty entry"
    );
    for rel in [
        "src/l5_ui/app/applink_spec.rs",
        "src/l5_ui/console/applink_chat_spec.rs",
    ] {
        let text = read(rel);
        assert!(text.contains(ENTRY), "{rel}");
        assert!(
            !text.contains("ae never writes that server option"),
            "{rel}"
        );
    }
}

/// A server whose launch added the entry beside both decoys.
fn launched(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    rig.start();
    for decoy in DECOYS {
        rig.seed(decoy);
    }
    let out = rig.launch();
    assert_eq!(out.0, Some(0), "launch: {out:?}");
    assert_eq!(exact_count(&rig.values()), 1, "the launch adds the entry");
    rig
}

/// The same server without the entry, its keys still bound: a sourced config
/// line that assigns the option replaces the whole list.
fn without_entry(tag: &str) -> Rig {
    let rig = launched(tag);
    let (ok, out) = rig.tmux(&["set-option", "-s", "terminal-features", DECOYS[0]]);
    assert!(ok, "replace the list: {out}");
    rig.seed(DECOYS[1]);
    assert_eq!(exact_count(&rig.values()), 0, "the entry is gone");
    rig
}

/// The report lines that name the exact entry as a word of its own, so neither
/// decoy counts.
fn naming_entry(report: &str) -> Vec<&str> {
    let splits = |ch: char| !(ch.is_ascii_alphanumeric() || "-:@*".contains(ch));
    report
        .lines()
        .filter(|line| {
            line.split(splits)
                .any(|word| word.trim_matches(':') == ENTRY)
        })
        .collect()
}

/// The report lines that tell a reader to detach and reattach.
fn telling_to_reattach(report: &str) -> Vec<&str> {
    report
        .lines()
        .filter(|line| {
            let line = line.to_lowercase();
            line.contains("detach") && line.contains("reattach")
        })
        .collect()
}

/// The setting is visible: an OK line names the server and its exact entry as
/// present. It may be the bindings row or a row of its own.
#[test]
fn doctor_names_the_entry_as_present_on_the_server_that_has_it() {
    let rig = launched("has");
    let sock = rig.sock.display().to_string();
    let (code, report, err) = rig.doctor();
    assert!(
        report.contains("bound to this ae"),
        "the server reads intact ({code:?}): {report}\n{err}"
    );
    assert!(
        naming_entry(&report).iter().any(|line| {
            line.starts_with("OK") && line.contains(&sock) && line.contains("present")
        }),
        "no OK line names {ENTRY} as present on {sock}: {report}"
    );
}

/// A launch or an upgrade adds the entry itself, so the next report is already
/// good. A client attached before still has one step to take.
#[test]
fn doctor_tells_an_earlier_client_to_reattach_when_the_entry_is_present() {
    let rig = launched("hint");
    let (code, report, err) = rig.doctor();
    let told = telling_to_reattach(&report);
    assert!(
        !told.is_empty(),
        "no detach and reattach ({code:?}): {report}\n{err}"
    );
    assert!(
        told.iter().all(|line| line.starts_with("OK")),
        "an intact server earns no warning: {told:?}"
    );
}

/// Before the first launch the keys and the entry are missing together.
#[test]
fn doctor_tells_an_earlier_client_to_reattach_before_the_first_launch() {
    let rig = Rig::new("fresh");
    rig.start();
    let (code, report, err) = rig.doctor();
    assert!(report.contains(MISSING), "({code:?}): {report}\n{err}");
    assert!(
        !telling_to_reattach(&report).is_empty(),
        "the repair omits detach and reattach: {report}"
    );
}

/// With every key bound, the entry alone is reason enough for the step.
#[test]
fn doctor_tells_an_earlier_client_to_reattach_when_only_the_entry_is_missing() {
    let rig = without_entry("only");
    let (code, report, err) = rig.doctor();
    assert!(report.contains(MISSING), "({code:?}): {report}\n{err}");
    assert!(
        !telling_to_reattach(&report).is_empty(),
        "the repair omits detach and reattach: {report}"
    );
}

/// Kept: a missing entry alone is a warning with the reassert words. It is no
/// failure and no OK line, and doctor repairs nothing.
#[test]
fn a_missing_entry_alone_stays_a_warning_that_doctor_does_not_repair() {
    let rig = without_entry("warn");
    let sock = rig.sock.display().to_string();
    let before = rig.values();
    let (code, report, err) = rig.doctor();
    assert_eq!(code, Some(0), "never a failure: {report}\n{err}");
    assert!(
        report.lines().any(|line| {
            line.starts_with("WARN") && line.contains(&sock) && line.contains(MISSING)
        }),
        "no warning names the missing entry on {sock}: {report}"
    );
    assert!(report.contains(REASSERT), "{report}");
    assert!(
        !report.contains("missing root "),
        "a key broke too: {report}"
    );
    assert!(
        !naming_entry(&report)
            .iter()
            .any(|line| line.starts_with("OK")),
        "an OK line names an entry the server lacks: {report}"
    );
    assert_eq!(rig.values(), before, "doctor changed the server");
}

/// Kept: a broken key is not a missing entry.
#[test]
fn a_broken_key_is_never_reported_as_a_missing_entry() {
    let rig = launched("key");
    let (ok, out) = rig.tmux(&["unbind-key", "-T", "root", "MouseDown1Status"]);
    assert!(ok, "the breakage: {out}");
    let (code, report, err) = rig.doctor();
    assert!(
        report.lines().any(|line| {
            line.starts_with("WARN") && line.contains("missing root MouseDown1Status")
        }),
        "no warning names the key ({code:?}): {report}\n{err}"
    );
    assert!(report.contains(REASSERT), "{report}");
    assert!(!report.contains(MISSING), "the entry is there: {report}");
}

/// Kept: a server that refuses the read has an unknown entry. This one has it,
/// and doctor may neither confirm it nor call it missing.
#[test]
fn an_entry_doctor_could_not_read_is_neither_present_nor_missing() {
    let rig = launched("unread");
    let sock = rig.sock.display().to_string();
    let refuse = "show-options=nosuchcommand";
    let (ok, out) = rig.tmux(&["set-option", "-s", "command-alias[100]", refuse]);
    assert!(ok, "refuse the read: {out}");
    let (answered, _) = rig.tmux(&["show-options", "-s", "-v", "terminal-features"]);
    assert!(!answered, "the server still answers the read");
    let (code, report, err) = rig.doctor();
    assert!(
        report.lines().any(|line| {
            line.starts_with("WARN") && line.contains(&sock) && line.contains("unreadable")
        }),
        "no warning says unreadable ({code:?}): {report}\n{err}"
    );
    assert!(
        !naming_entry(&report)
            .iter()
            .any(|line| line.starts_with("OK")),
        "an OK line names an unread entry: {report}"
    );
    assert!(!report.contains(MISSING), "unread is not missing: {report}");
}

/// Kept: without a server the row stays quiet and nothing speaks of the entry
/// or of a client.
#[test]
fn doctor_says_nothing_about_the_entry_without_a_server() {
    let rig = Rig::new("none");
    let (code, report, err) = rig.doctor();
    assert!(
        report
            .lines()
            .any(|line| line.starts_with("OK") && line.contains("nothing to check")),
        "no quiet row ({code:?}): {report}\n{err}"
    );
    assert!(naming_entry(&report).is_empty(), "{report}");
    assert!(telling_to_reattach(&report).is_empty(), "{report}");
}

/// A reader searches the page for the words doctor prints.
#[test]
fn the_troubleshooting_page_names_the_entry_and_the_reattach() {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/troubleshooting.md");
    let text = std::fs::read_to_string(&page).unwrap_or_else(|err| panic!("the page: {err}"));
    let lacks: Vec<&str> = [ENTRY, "reattach"]
        .into_iter()
        .filter(|word| !text.contains(word))
        .collect();
    assert!(lacks.is_empty(), "docs/troubleshooting.md lacks {lacks:?}");
}
