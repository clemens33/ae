//! A command of ae as a person types it: in a terminal of the fixture's own tmux server. The gates
//! here hold a fake back, so a test decides how long the command waits for its seat (slice jroot).

#![allow(
    clippy::disallowed_methods,
    reason = "the receipts and the gates are files of the calling fixture, in its own scratch"
)]

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::cli::Runner;
use super::codexfake::{self, Plan};
use super::support::{edit_once, evidence};

/// A wait that ends before this says nothing.
pub(crate) const PATIENCE: Duration = Duration::from_secs(3);

/// How long a test without a line to look for holds a seat back: longer than [`PATIENCE`], and
/// shorter than each limit of ae.
pub(crate) const HELD: Duration = Duration::from_secs(5);

/// How long a test looks for a line. A start text has 30 s for its box, so a seat that is let go
/// after this still takes the text.
const SIGHT: Duration = Duration::from_secs(25);

/// Which stream of a command has the terminal. The other one goes to a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shown {
    /// What a person sees who types the command: the screen holds nothing but its errors.
    Errors,
    /// Its errors go where those of an agent go. It still stands in a terminal.
    Output,
}

/// One command in a session of its own, in the folder of its `Runner` or in the scratch.
pub(crate) struct Typed<T> {
    tmux: T,
    pane: String,
    began: Instant,
    /// Ends in `file` for the stream without a terminal and in `code` for the exit code.
    receipts: PathBuf,
    /// Its scratch is the default home of the command.
    _command: Runner,
}

impl<T: Fn(&[&str]) -> (bool, String)> Typed<T> {
    #[track_caller]
    pub(crate) fn new(tmux: T, scratch: &Path, command: Runner, shown: Shown) -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let name = format!("terminal-{}", SERIAL.fetch_add(1, Ordering::Relaxed));
        let receipts = scratch.join(&name);
        let mut line = String::from("env -i TERM=\"$TERM\"");
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                let _ = write!(line, " {}={}", key.to_string_lossy(), word(value));
            }
        }
        for part in std::iter::once(command.get_program()).chain(command.get_args()) {
            let _ = write!(line, " {}", word(part));
        }
        let away = match shown {
            Shown::Errors => ">",
            Shown::Output => "2>",
        };
        let _ = write!(
            line,
            " {away}{}; printf %s \"$?\" >{}; exec sleep 600",
            word(receipts.with_extension("file").as_os_str()),
            word(receipts.with_extension("code").as_os_str()),
        );
        let folder = command.get_current_dir().unwrap_or(scratch);
        let (stands, pane) = tmux(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-s",
            &name,
            "-x",
            "220",
            "-y",
            "50",
            "-c",
            &folder.display().to_string(),
            "/bin/sh",
            "-c",
            &line,
        ]);
        assert!(stands, "SETUP: a terminal for the command");
        Self {
            tmux,
            pane: pane.trim().to_owned(),
            began: Instant::now(),
            receipts,
            _command: command,
        }
    }

    /// How long ago the command was typed.
    pub(crate) fn age(&self) -> Duration {
        self.began.elapsed()
    }

    /// The stream without a terminal.
    pub(crate) fn file(&self) -> String {
        std::fs::read_to_string(self.receipts.with_extension("file")).unwrap_or_default()
    }

    /// Both streams as they are now, the terminal first.
    pub(crate) fn said(&self) -> String {
        let (read, screen) =
            (self.tmux)(&["capture-pane", "-p", "-J", "-S", "-", "-t", &self.pane]);
        assert!(read, "the terminal of the command stands");
        format!("{}\n{}", screen.trim_end(), self.file())
    }

    /// The lines of both streams that say what the command waits for.
    pub(crate) fn waits(&self) -> Vec<String> {
        self.said()
            .lines()
            .filter(|line| line.contains("waiting for"))
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    /// The age at which `line` stood there. `None`: the command ended without it, or it never
    /// came.
    pub(crate) fn sees(&self, line: &str) -> Option<Duration> {
        let until = Instant::now() + SIGHT;
        loop {
            // Read first: a line can come right before the end.
            let last = self.code().is_some() || Instant::now() >= until;
            if self.waits().iter().any(|said| said == line) {
                return Some(self.age());
            }
            if last {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn code(&self) -> Option<String> {
        std::fs::read_to_string(self.receipts.with_extension("code"))
            .ok()
            .filter(|code| !code.is_empty())
    }

    /// Wait for the end of the command, and answer with its exit code.
    #[track_caller]
    pub(crate) fn ends(&self) -> String {
        evidence("the end of the command", || {
            self.code().ok_or_else(|| self.said())
        })
    }
}

fn word(text: &OsStr) -> String {
    ae::launch::shell_quote(&text.to_string_lossy())
}

/// A file. As long as it exists, something does not go on.
pub(crate) struct Gate(PathBuf);

impl Gate {
    /// The gate at `path`, which is open.
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// The test that holds while the gate is shut, as perl and a shell both read it.
    pub(crate) fn when_shut(&self) -> String {
        format!("-e '{}'", self.0.display())
    }

    #[track_caller]
    pub(crate) fn shut(&self) {
        let made = std::fs::write(&self.0, "");
        assert!(made.is_ok(), "SETUP: {}: {made:?}", self.0.display());
    }

    #[track_caller]
    pub(crate) fn open(&self) {
        let gone = std::fs::remove_file(&self.0);
        assert!(gone.is_ok(), "SETUP: {}: {gone:?}", self.0.display());
    }
}

/// Install a Codex as `program`, with its files in `dir`. Its input box is not ready as long as its
/// gate is shut. Its frames need a pane of 200 columns.
#[track_caller]
pub(crate) fn held_codex(program: &Path, dir: &Path) -> Gate {
    let plan = Plan {
        late: Duration::ZERO,
        ..Plan::KNOWN
    };
    codexfake::install(program, dir, plan);
    let gate = Gate::new(dir.join("codex.shut"));
    let script = std::fs::read_to_string(program).unwrap_or_default();
    let held = edit_once(&script, "time - $since < $starting", &gate.when_shut());
    let made = std::fs::write(program, held);
    assert!(made.is_ok(), "SETUP: {}: {made:?}", program.display());
    crate::warm::script(program);
    gate
}

/// Wait until the Codex with its files in `dir` stands before its shut gate.
#[track_caller]
pub(crate) fn codex_waits(dir: &Path) {
    let state = dir.join("codex.state");
    evidence("a Codex that is not ready", || {
        let now = std::fs::read_to_string(&state).unwrap_or_default();
        if now == "start" { Ok(()) } else { Err(now) }
    });
}

/// What [`codexfake::taken`] shows of one start text that a ready box took.
pub(crate) const TAKEN: [&str; 3] = ["paste ready", "enter ready draft", "turn sent"];
