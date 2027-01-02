//! `relaunch`: bringing ONE provably dead seat back, against a REAL tmux server.
//!
//! The whole operation runs. A seat's pane is stamped and its tool started by
//! pasting the very `_run` line a launch would paste; the tool is a fake that
//! exits on demand, so a seat can be made DEAD the way the field case was —
//! tool gone, pane sitting at its shell.
//!
//! THE FAKE IS A COPY OF THE PERL INTERPRETER, named after the tool it stands
//! in for, because the identity proof is about the process NAME. Measured
//! 2026-09-18: a SYMLINK to the interpreter reports `perl` to
//! `pane_current_command` on macOS (and to both readers on Linux), which would
//! move the proof onto whichever arm happened to fire on the developer's
//! machine. A copy reports the invoked name to `ps` on both platforms and to
//! tmux as well, so both arms of the identity check see the seat's tool.
//! Consequence, stated because it is a real limit of these fixtures: the
//! end-to-end pins do not isolate which arm fired. The arms are pinned apart
//! in `seat_relaunch`'s own unit tests.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

mod refresh_spec;
mod seatwait_spec;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::ae;
use super::phase2::run_tmux;
use super::support::{PANE_WAIT, SETUP_WAIT, first_pane, pane_command, try_first_pane};

/// The fake agent: it records the argv and working directory it was launched
/// with, logs everything the pane sends it, and EXITS on demand.
///
/// `__COMPOSED__` decides whether it draws an input box a delivery can prove
/// ready. A fake that never draws one is how the undelivered launch turn is
/// pinned without faking a submit.
///
/// `__FRAME__` decides whether it draws claude's MEASURED harness frame — the
/// one `harness_state::classify` reads — so a running seat can be presented to
/// `reseat`'s stop as provably IDLE, or, when the `__BUSY__` file appears, as
/// provably mid-turn. Every other fake draws a frame that grammar does not
/// own, which is how the UNKNOWN arm is pinned.
const FAKE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $exit = "__EXIT__";
my $argv0 = "__ARGV0__";
# A real TUI restores the terminal on its way out. A fake that does not leaves
# the pane's tty in raw mode, where C-c is a byte rather than a signal and the
# shell the seat falls back to is not the shell a human would find.
sub bye { system("stty sane 2>/dev/null"); exit 0; }
exit 0 if -e $exit;
open(my $log, '>>', "__LAUNCHED__") or die;
print $log join(" ", @ARGV), "\n";
print $log "cwd=" . `pwd`;
close($log);
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
my $composed = __COMPOSED__;
my $frame = __FRAME__;
my $busyfile = "__BUSY__";
my $limitfile = "__LIMIT__";
my $draftfile = "__DRAFT__";
my $hook = "\xe2\x8e\xbf";
my $rail = "\xe2\x94\x83";
my $corner = "\xe2\x95\xb9";
my $block = "\xe2\x96\x80";
my $ellipsis = "\xe2\x80\xa6";
my $dot = "\xc2\xb7";
my $bar = "\xe2\x94\x80" x 60;
my $caret = "\xe2\x9d\xaf";
my $brain = "\xf0\x9f\xa7\xa0";
my $chev = "\xe2\x8f\xb5";
my $spin = "\xe2\x9c\xb3";
my $done = "\xe2\x9c\xbb";
sub busy_now {
    return ((-e $busyfile) ? 1 : 0) . ((-e $limitfile) ? 1 : 0) . ((-e $draftfile) ? 1 : 0);
}
# Names the frame this fake drew LAST, once its bytes are written, so a test
# can wait for the frame rather than for the process.
sub drawn {
    my $drawn = "__DRAWN__.$$";
    open(my $fh, '>', "$drawn.tmp") or die;
    print $fh shift;
    close($fh);
    rename("$drawn.tmp", $drawn) or die;
}
sub draw {
    my ($busy, $limit, $draft) = split(//, shift);
    print "\e[H\e[2J";
    if ($frame) {
        # The row directly above the box is what says whether a turn is
        # running: claude draws its spinner there while it works and a
        # `done` summary when it is finished, and the classifier reads the
        # last such row in the pane's recent history. At its usage limit it
        # draws its own limit row there instead of the summary.
        print "  $hook  You've hit your session limit $dot resets 3pm\r\n" if $limit;
        if ($busy) {
            print "$spin Thinking$ellipsis (3s $dot esc to interrupt)\r\n";
        } elsif (!$limit) {
            print "$done Fake $dot done (0s)\r\n";
        }
        print "$bar\r\n";
        print $draft ? "$caret half a sentence\r\n" : "$caret \r\n";
        print "$bar\r\n";
        print "$brain Opus 5 $dot fake\r\n";
        print "$chev$chev accept edits on\r\n";
        drawn($busy ? "esc to interrupt"
            : $draft ? "half a sentence"
            : $limit ? "hit your session limit"
            : "done (0s)");
    } elsif ($composed) {
        print "opencode\r\n";
        print "$rail\r\n";
        print "$rail  Ask anything$ellipsis \"Fix broken tests\"\r\n";
        print "$rail\r\n";
        print "$rail  Build $dot fake model\r\n";
        print "$corner", ($block x 60), "\r\n";
        print "tab agents  ctrl+p commands\r\n";
        drawn("Ask anything");
    } else {
        print "fake agent is starting\r\n";
        drawn("fake agent is starting");
    }
}
my $shown = busy_now();
draw($shown);
while (1) {
    bye() if -e $exit;
    # A tool whose argv names the shell: what tmux reads for a pane whose
    # tool the kernel hides from its reader.
    $0 = 'sh' if -e $argv0 && $0 ne 'sh';
    if ($frame) {
        my $now = busy_now();
        if ($now ne $shown) { draw($now); $shown = $now; }
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        my $chunk = '';
        sysread(STDIN, $chunk, 4096);
        open(my $fh, '>>', "__RECEIVED__") or die;
        print $fh $chunk;
        close($fh);
    }
}
"#;

/// One interpreter COPY per tool class, each named for the tool it stands in
/// for, and the `[profiles]` block that points at them.
fn fakes(scratch: &Path, tools: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mut profiles = String::from("[profiles]\n");
    for (tool, composed, frame) in [
        ("opencode", "1", "0"),
        ("grok", "0", "0"),
        ("codex", "0", "0"),
        ("agy", "0", "0"),
        // The ONE fake that draws a frame `harness_state::classify` owns.
        ("claude", "0", "1"),
    ] {
        let bin = tools.join(tool);
        assert!(
            std::fs::copy("/usr/bin/perl", &bin).is_ok(),
            "the interpreter copies"
        );
        assert!(
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).is_ok(),
            "an executable fake"
        );
        let script = scratch.join(format!("{tool}.pl"));
        let body = FAKE
            .replace("__EXIT__", &scratch.join("__EXIT__").display().to_string())
            .replace(
                "__ARGV0__",
                &scratch.join("__ARGV0__").display().to_string(),
            )
            .replace(
                "__LAUNCHED__",
                &scratch.join("launched").display().to_string(),
            )
            .replace(
                "__RECEIVED__",
                &scratch.join("received").display().to_string(),
            )
            .replace("__COMPOSED__", composed)
            .replace("__FRAME__", frame)
            .replace("__BUSY__", &scratch.join("__BUSY__").display().to_string())
            .replace(
                "__LIMIT__",
                &scratch.join("__LIMIT__").display().to_string(),
            )
            .replace(
                "__DRAFT__",
                &scratch.join("__DRAFT__").display().to_string(),
            )
            .replace("__DRAWN__", &scratch.join("drawn").display().to_string());
        assert!(std::fs::write(&script, body).is_ok(), "the fake body");
        let _ = writeln!(
            profiles,
            "fake-{tool} = \"{} {}\"",
            bin.display(),
            script.display()
        );
    }
    // TWO ACCOUNTS OF ONE TOOL. The same fake, the same script, and nothing
    // different but the config home each names — the shape `reseat`'s account
    // carry exists for, and one a profile can only express as a leading
    // assignment on an otherwise identical command.
    for account in ["a", "b"] {
        let _ = writeln!(
            profiles,
            "fake-claude-{account} = \"CLAUDE_CONFIG_DIR={} {} {}\"",
            scratch.join(format!("home-{account}")).display(),
            tools.join("claude").display(),
            scratch.join("claude.pl").display()
        );
    }
    profiles
}

/// One isolated server with a live session, a v2 meta, and a `[profiles]` that
/// names a fake for each tool class the pins need.
pub struct Rig {
    pub scratch: PathBuf,
    pub sock: PathBuf,
    pub dir: PathBuf,
    pub session: String,
    pub main_pane: String,
}

impl Rig {
    pub fn new(tag: &str) -> Self {
        Self::on_server(tag, None)
    }

    /// A second session on the tmux server of `self`, with a home of its own.
    pub fn beside(&self, tag: &str) -> Self {
        Self::on_server(tag, Some(self.sock.clone()))
    }

    fn on_server(tag: &str, server: Option<PathBuf>) -> Self {
        let scratch = super::cli::OwnedScratch::root("rl", tag).keep();
        let tools = scratch.join("tools");
        assert!(std::fs::create_dir_all(&tools).is_ok(), "a tools dir");
        let session = format!("rl{tag}");
        let dir = scratch.join("sessions").join(&session);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
        let work = scratch.join("work");
        assert!(std::fs::create_dir_all(&work).is_ok(), "a working copy");

        let profiles = fakes(&scratch, &tools);
        let config = scratch.join("config");
        assert!(
            std::fs::write(
                &config,
                format!("{profiles}\n[workspace]\nmain = lead\nlayout = vertical\n"),
            )
            .is_ok(),
            "a config"
        );
        let sock = server.unwrap_or_else(|| scratch.join("sock"));
        let rig = Self {
            scratch: scratch.clone(),
            sock,
            dir,
            session: session.clone(),
            main_pane: String::new(),
        };
        assert!(
            rig.tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-x",
                "200",
                "-y",
                "40",
                "-s",
                &session,
                // EXPLICIT: the pane shell must not be inherited from $SHELL,
                // or a pin that turns on the recorded tool being read as a
                // shell would depend on the developer's own login shell.
                // The `exec` collapses tmux's `$SHELL -c` wrapper, which dash
                // would otherwise keep as the pane pid.
                "exec /bin/sh",
            ])
            .0,
            "the session starts"
        );
        // Wait for a successful pane read (#293); a failed client read is
        // not evidence that the pane is missing. The shared setup bound keeps
        // the 10 s wall clock; the context below names this rig.
        let main_pane = try_first_pane(
            |args| rig.tmux(args),
            &["-s", "-t", &session],
            Instant::now() + SETUP_WAIT,
        )
        .unwrap_or_else(|why| {
            panic!(
                "Rig::new({tag}): no main pane in session {session} on {} within {SETUP_WAIT:?}; {why}",
                rig.sock.display()
            )
        });
        for (option, value) in [("@ae_agent", "lead"), ("@ae_slot", "main")] {
            assert!(
                rig.tmux(&["set-option", "-p", "-t", &main_pane, option, value])
                    .0
            );
        }
        assert!(
            std::fs::write(
                rig.dir.join("meta"),
                format!(
                    "session={session}\nwork_dir={}\norigin={}\nmode=local\nlayout=vertical\nconfig={}\nmain_pane={main_pane}\ntmux_server_kind=socket\ntmux_server={}\nschema=2\nseat.main=lead\nprofile.main=fake-opencode\nagent_bin.main=opencode\n",
                    work.display(),
                    scratch.display(),
                    config.display(),
                    rig.sock.display(),
                ),
            )
            .is_ok(),
            "a v2 meta"
        );
        let mut rig = rig;
        rig.main_pane = main_pane;
        rig
    }

    pub fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(self.sock.clone()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch)
    }

    /// Run one core subcommand as the LEAD's pane — the caller every pin uses.
    pub fn run(&self, sub: &str, tail: &[&str]) -> (Option<i32>, String, String) {
        self.run_from(&self.main_pane.clone(), sub, tail)
    }

    fn run_from(&self, pane: &str, sub: &str, tail: &[&str]) -> (Option<i32>, String, String) {
        let out = ae()
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", pane)
            .env("AE_HOME", &self.scratch)
            .env_remove("AE_SENDER_OVERRIDE")
            .arg(sub)
            .arg(&self.dir)
            .args(tail)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run one TOP-LEVEL command — argv exactly as a human types it, with no
    /// session directory operand. `reseat` takes a session NAME and reads the
    /// durable world, so it is entered here rather than through the helper
    /// form above.
    pub fn run_top(&self, pane: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let out = ae()
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", pane)
            .env("AE_HOME", &self.scratch)
            .env_remove("AE_SENDER_OVERRIDE")
            .args(args)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// [`Rig::run`] with `<scratch>/seam` in front of the shadowed `PATH`,
    /// where [`Rig::ps_seam`] puts a `ps` that hides `hide`. The pane's own
    /// `PATH` is left as the rig gave it.
    #[cfg(target_os = "linux")]
    pub fn run_seamed(&self, sub: &str, tail: &[&str]) -> (Option<i32>, String, String) {
        let shadowed = super::cli::shadowed_path();
        let out = ae()
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", &self.main_pane)
            .env("AE_HOME", &self.scratch)
            .env("PATH", format!("{}:{shadowed}", self.seam().display()))
            .env_remove("AE_SENDER_OVERRIDE")
            .arg(sub)
            .arg(&self.dir)
            .args(tail)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The directory [`Rig::run_seamed`] puts first on `PATH`.
    #[cfg(target_os = "linux")]
    fn seam(&self) -> PathBuf {
        self.scratch.join("seam")
    }

    /// A `ps` for [`Rig::run_seamed`] that lists neither `hide` nor knows them.
    #[cfg(target_os = "linux")]
    pub fn ps_seam(&self, hide: &[u32]) {
        assert!(std::fs::create_dir_all(self.seam()).is_ok(), "a seam dir");
        crate::warm::script(&super::autotrust_spec::write_ps_seam(
            &self.seam(),
            hide,
            &[],
        ));
    }

    /// Add a seat: its meta rows, a stamped pane, and its tool STARTED the way
    /// a launch starts one — by pasting the seat's own `_run` line.
    pub fn seat(&self, slot: &str, name: &str, tool: &str) -> String {
        self.seat_rows(slot, name, tool, tool);
        let pane = self.new_pane(slot, name);
        self.start(&pane, slot, tool);
        pane
    }

    pub fn seat_rows(&self, slot: &str, name: &str, profile_tool: &str, agent_bin: &str) {
        let meta = self.dir.join("meta");
        let mut text = std::fs::read_to_string(&meta).unwrap_or_default();
        let _ = writeln!(
            text,
            "seat.{slot}={name}\nprofile.{slot}=fake-{profile_tool}\nagent_bin.{slot}={agent_bin}"
        );
        assert!(std::fs::write(&meta, text).is_ok(), "the seat's rows");
    }

    pub fn new_pane(&self, slot: &str, name: &str) -> String {
        self.new_pane_running(slot, name, "/bin/sh")
    }

    /// The same pane, with the START command named: `respawn-pane` re-runs it,
    /// which is how a pin can decide what comes back after a stop.
    /// The `exec` collapses tmux's `$SHELL -c` wrapper — dash would keep it
    /// as the pane pid — so the pane pid IS the command, as on a production
    /// seat pane (which starts with no command at all).
    pub fn new_pane_running(&self, slot: &str, name: &str, command: &str) -> String {
        let start = format!("exec {command}");
        let (ok, pane) = self.tmux(&[
            "new-window",
            "-d",
            "-t",
            &self.session,
            "-P",
            "-F",
            "#{pane_id}",
            &start,
        ]);
        assert!(ok, "a pane for {slot}");
        let pane = pane.trim().to_owned();
        for (option, value) in [("@ae_agent", name), ("@ae_slot", slot)] {
            assert!(
                self.tmux(&["set-option", "-p", "-t", &pane, option, value])
                    .0
            );
        }
        pane_command(
            |args| self.tmux(args),
            &pane,
            Instant::now() + PANE_WAIT,
            super::support::is_shell,
        );
        pane
    }

    /// Paste the seat's `_run` line and wait for its TOOL to take the pane.
    ///
    /// Waiting for "not a shell" is not enough and was measured racing: the
    /// pane runs ae's own binary before it runs the tool, so `_run` itself
    /// holds the foreground for a moment. A fixture that started measuring
    /// there would hand the product a pane whose agent has not been exec'd yet.
    pub fn start(&self, pane: &str, slot: &str, tool: &str) {
        crate::warm::perl(&self.scratch.join("tools").join(tool));
        let line = format!(
            "{} _run {} {slot}",
            env!("CARGO_BIN_EXE_ae"),
            self.dir.display()
        );
        assert!(self.tmux(&["send-keys", "-t", pane, &line, "Enter"]).0);
        for _ in 0..200 {
            if let Some(pid) = self.tool_pid(pane, tool) {
                // A running tool is not yet a drawn one, and a frame is what
                // the product reads.
                self.wait_drawn(pane, pid, None);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "the seat's tool '{tool}' should own pane {pane}, saw '{}'",
            self.pane_cmd(pane)
        );
    }

    /// Make every fake exit, and wait for the pane to fall back to its shell —
    /// the field case this whole verb exists for.
    pub fn kill_tools(&self, pane: &str) {
        assert!(std::fs::write(self.scratch.join("__EXIT__"), "").is_ok());
        assert!(
            self.wait_until(pane, is_shell),
            "the tool should exit, pane still shows '{}'",
            self.pane_cmd(pane)
        );
        assert!(std::fs::remove_file(self.scratch.join("__EXIT__")).is_ok());
    }

    /// Put the frame-drawing fake into its BUSY frame, and wait until the
    /// pane actually shows it — the fake redraws on its own poll, so a test
    /// that ran straight on would race its own setup.
    pub fn mark_busy(&self, pane: &str) {
        self.mark(pane, "__BUSY__", "esc to interrupt");
    }

    /// The same, for claude's own usage-limit row drawn above its box.
    pub fn mark_limited(&self, pane: &str) {
        self.mark(pane, "__LIMIT__", "hit your session limit");
    }

    /// Take the limit row away again, and the frames above it: the fake clears
    /// its screen with `\e[2J`, which tmux copies into the pane's history above
    /// the new frame, where the watchdog's capture would still read the row.
    pub fn unmark_limited(&self, pane: &str) {
        assert!(std::fs::remove_file(self.scratch.join("__LIMIT__")).is_ok());
        let pid = self.tool_pid(pane, "claude");
        let pid = pid.unwrap_or_else(|| panic!("the frame-drawing fake runs in {pane}"));
        self.wait_drawn(pane, pid, Some("done (0s)"));
        assert!(self.tmux(&["clear-history", "-t", pane]).0);
    }

    /// The same, for a human's half-typed draft in the box.
    pub fn mark_draft(&self, pane: &str) {
        self.mark(pane, "__DRAFT__", "half a sentence");
    }

    fn mark(&self, pane: &str, file: &str, want: &str) {
        assert!(std::fs::write(self.scratch.join(file), "").is_ok());
        let pid = self.tool_pid(pane, "claude");
        let pid = pid.unwrap_or_else(|| panic!("the frame-drawing fake runs in {pane}"));
        self.wait_drawn(pane, pid, Some(want));
    }

    /// Wait until the fake `pid` has DRAWN a frame — `want`'s, when named —
    /// and the pane shows it. The fake names its last frame only after writing
    /// it and redraws only when a marker file changes, so what this sees stays.
    fn wait_drawn(&self, pane: &str, pid: u32, want: Option<&str>) {
        let marker = self.scratch.join(format!("drawn.{pid}"));
        let deadline = std::time::Instant::now() + Duration::from_mins(1);
        let mut drawn = String::new();
        while std::time::Instant::now() < deadline {
            drawn = std::fs::read_to_string(&marker).unwrap_or_default();
            if !drawn.is_empty()
                && want.is_none_or(|want| drawn == want)
                && self.capture(pane).contains(&drawn)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "the fake {pid} should draw {want:?} in {pane}; it last drew {drawn:?}, the pane shows:\n{}",
            self.capture(pane)
        );
    }

    /// One `display-message` field of a pane, for the facts a stop must keep.
    pub fn pane_fact(&self, pane: &str, format: &str) -> String {
        self.tmux(&["display-message", "-p", "-t", pane, format])
            .1
            .trim()
            .to_owned()
    }

    pub fn capture(&self, pane: &str) -> String {
        self.tmux(&["capture-pane", "-p", "-t", pane]).1
    }

    fn pane_cmd(&self, pane: &str) -> String {
        self.tmux(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_current_command}",
        ])
        .1
        .trim()
        .to_owned()
    }

    fn wait_until(&self, pane: &str, want: impl Fn(&str) -> bool) -> bool {
        for _ in 0..200 {
            if want(&self.pane_cmd(pane)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    pub fn meta(&self) -> String {
        std::fs::read_to_string(self.dir.join("meta")).unwrap_or_default()
    }

    pub fn meta_row(&self, key: &str) -> String {
        self.meta()
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")).map(ToOwned::to_owned))
            .unwrap_or_default()
    }

    pub fn events(&self) -> String {
        std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }

    /// The journal up to and including its last newline. A daemon may be
    /// appending while a test polls, and an unlocked read can end inside that
    /// append, even inside one character: the line without its newline is not
    /// whole yet, so a parsing reader skips it and sees it on its next read.
    pub fn complete_events(&self) -> String {
        whole_lines(std::fs::read(self.dir.join("events.jsonl")).unwrap_or_default())
    }

    pub fn received(&self) -> String {
        std::fs::read_to_string(self.scratch.join("received")).unwrap_or_default()
    }

    pub fn launched(&self) -> String {
        std::fs::read_to_string(self.scratch.join("launched")).unwrap_or_default()
    }

    pub fn tool_pid(&self, pane: &str, name: &str) -> Option<u32> {
        let pid: u32 = self
            .tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
            .1
            .trim()
            .parse()
            .ok()?;
        let table = ae::procs::snapshot()?;
        // A DIRECT child, because that is the structure production has:
        // production seat panes start with NO pane command, so the pane pid
        // IS the shell and the tool its direct child. Every rig pane below
        // starts its command with `exec` so the same holds here.
        table
            .iter()
            .find(|proc| proc.ppid == pid && proc.comm.rsplit('/').next() == Some(name))
            .map(|proc| proc.pid)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // BEST EFFORT, and never a second panic: a failing assertion must
        // report ITS OWN reason, and a destructor that panics while the test
        // is already unwinding aborts the process and hides it.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = self.tmux(&["kill-server"]);
        }));
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

fn is_shell(cmd: &str) -> bool {
    matches!(cmd, "sh" | "bash" | "zsh" | "dash" | "fish" | "")
}

// ---- the seat comes back --------------------------------------------------

#[test]
fn a_dead_fixed_seat_comes_back_in_its_own_pane_on_its_own_slot() {
    let rig = Rig::new("back");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let before = rig.meta_row("launch_time.worker.1");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        out.contains("relaunched w1") && out.contains(&pane) && out.contains("worker.1"),
        "the line names the agent, its pane and its slot: {out}"
    );
    // THE SAME PANE AND THE SAME SLOT — not a new one beside the old.
    assert_eq!(
        rig.tmux(&[
            "list-panes",
            "-s",
            "-t",
            &rig.session,
            "-F",
            "#{pane_id}|#{@ae_slot}"
        ])
        .1
        .lines()
        .filter(|line| line.ends_with("|worker.1"))
        .collect::<Vec<_>>(),
        vec![format!("{pane}|worker.1")],
        "exactly one pane still carries the slot, and it is the original"
    );
    // The seat's OWN TOOL, proven the way the watchdog's latch release proves it.
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "the recorded binary runs beneath the pane again"
    );
    let after = rig.meta_row("launch_time.worker.1");
    assert!(
        !after.is_empty() && after != before,
        "the post-exec stamp advanced: {before:?} -> {after:?}"
    );
    assert!(
        rig.events().contains("\"action\":\"relaunch\""),
        "the relaunch is recorded: {}",
        rig.events()
    );
}

#[test]
fn a_seat_whose_tool_is_a_class_ae_never_waits_for_comes_back_too() {
    // `wait_for_process = false`: the launch's own start wait returns at once
    // for this class, so the relaunch's identity observation is the ONLY thing
    // standing between the paste and a claim that the seat is up.
    let rig = Rig::new("unwatched");
    rig.seat_rows("spawned.1", "helper", "grok", "grok");
    let pane = rig.new_pane("spawned.1", "helper");
    rig.start(&pane, "spawned.1", "grok");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["helper"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        rig.tool_pid(&pane, "grok").is_some(),
        "the unwatched tool runs beneath the pane again"
    );
}

// ---- the refusals ---------------------------------------------------------

#[test]
fn a_live_seat_is_refused_and_nothing_is_pasted_into_it() {
    let rig = Rig::new("live");
    let pane = rig.seat("worker.1", "w1", "opencode");

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("is running") && err.contains(&pane),
        "the refusal names the state and the pane: {err}"
    );
    // PANE BYTES ARE NOT EVIDENCE: the fake logs everything it is sent, so an
    // EMPTY receipt is the proof that nothing was typed at the live agent.
    assert!(
        rig.received().is_empty(),
        "the live agent received: {:?}",
        rig.received()
    );
}

/// What `ps` prints for one process's group, its terminal's foreground group
/// and that terminal, word by word.
#[cfg(target_os = "linux")]
fn ps_row(ps: &Path, pid: &str) -> Vec<String> {
    let out = super::cli::helper(ps)
        .args(["-o", "pgid=,tpgid=,tty=", "-p", pid])
        .output()
        .unwrap_or_else(|why| panic!("setup: {}: {why}", ps.display()));
    assert!(out.status.success(), "setup: ps has a row for {pid}");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// The pids `ps -A` lists, as the plain snapshot asks for them.
#[cfg(target_os = "linux")]
fn ps_listed(ps: &Path) -> Vec<String> {
    let out = super::cli::helper(ps)
        .args(["-A", "-o", "pid=,ppid=,comm="])
        .output()
        .unwrap_or_else(|why| panic!("setup: {}: {why}", ps.display()));
    assert!(out.status.success(), "setup: ps lists the table");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|row| row.split_whitespace().next().map(str::to_owned))
        .collect()
}

/// Where the kernel hides a seat's tool from its reader, tmux names the
/// pane's shell and `ps` lists neither the tool nor pid 1, while the shell's
/// own row names the tool's group as its terminal's foreground. ae cannot
/// prove that seat dead: it refuses, names why, and types nothing into it.
#[cfg(target_os = "linux")]
#[test]
fn a_seat_whose_foreground_the_process_table_hides_is_refused_and_nothing_is_pasted() {
    use super::autotrust_spec::real_ps;
    let rig = Rig::new("hidden");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let tool = rig
        .tool_pid(&pane, "opencode")
        .unwrap_or_else(|| panic!("setup: the tool runs"));
    assert!(std::fs::write(rig.scratch.join("__ARGV0__"), "").is_ok());
    assert!(
        rig.wait_until(&pane, |cmd| cmd == "sh"),
        "setup: tmux reads the pane's shell, saw '{}'",
        rig.pane_cmd(&pane)
    );
    let root = rig.pane_fact(&pane, "#{pane_pid}");
    let front = ps_row(&real_ps(), &root);
    assert_eq!(
        front.get(1),
        Some(&tool.to_string()),
        "setup: the tool's group holds the pane's terminal: {front:?}"
    );
    rig.ps_seam(&[1, tool]);
    let listed = ps_listed(&rig.seam().join("ps"));
    assert!(
        listed.contains(&root)
            && !listed.contains(&tool.to_string())
            && !listed.iter().any(|pid| pid == "1"),
        "setup: the shell is listed, the tool and pid 1 are not: {listed:?}"
    );

    let (code, out, err) = rig.run_seamed("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("cannot prove 'w1' dead") && err.contains("the process table does not show"),
        "the refusal names the hidden foreground: {err}"
    );
    assert!(
        rig.received().is_empty(),
        "the hidden tool received: {:?}",
        rig.received()
    );
    assert!(
        Path::new(&format!("/proc/{tool}")).exists(),
        "the hidden tool still runs"
    );
}

/// The same restricted table over a seat whose tool is really gone: its shell
/// holds its own terminal again, so the seat is proven dead and comes back
/// exactly as on a host that shows every process.
#[cfg(target_os = "linux")]
#[test]
fn a_dead_seat_under_a_restricted_process_table_comes_back_as_before() {
    use super::autotrust_spec::real_ps;
    let rig = Rig::new("hgone");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let root = rig.pane_fact(&pane, "#{pane_pid}");
    assert_eq!(
        ps_row(&real_ps(), &root).get(1),
        Some(&root),
        "setup: the shell holds its terminal again"
    );
    rig.ps_seam(&[1]);
    let listed = ps_listed(&rig.seam().join("ps"));
    assert!(
        listed.contains(&root) && !listed.iter().any(|pid| pid == "1"),
        "setup: a restricted table that lists the shell: {listed:?}"
    );

    let (code, out, err) = rig.run_seamed("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "the recorded binary runs beneath the pane again"
    );
}

#[test]
fn a_missing_pane_a_dead_pane_and_a_busy_pane_are_three_different_refusals() {
    let rig = Rig::new("ladder");
    let pane = rig.seat("worker.1", "w1", "opencode");

    // 1. NO PANE. A raw pane id resolves without enumerating, so this reaches
    //    the ladder and the probe owns it — deterministic, never a race.
    let (gone_code, _, gone) = rig.run("_relaunch", &["%987"]);
    assert_eq!(gone_code, Some(1), "{gone}");
    assert!(
        gone.contains("is gone") && gone.contains("does not recreate"),
        "a missing pane names the gap and the route: {gone}"
    );

    // 2. BUSY. A process under the seat's shell is not an idle shell, whatever
    //    the dead agent did.
    rig.kill_tools(&pane);
    assert!(rig.tmux(&["send-keys", "-t", &pane, "sleep 30", "Enter"]).0);
    assert!(
        rig.wait_until(&pane, |cmd| cmd == "sleep"),
        "the child runs"
    );
    let (busy_code, _, busy) = rig.run("_relaunch", &["w1"]);
    assert_eq!(busy_code, Some(1), "{busy}");
    assert!(
        busy.contains("is BUSY"),
        "a pane with work under it is refused as busy: {busy}"
    );

    // 3. DEAD PANE. tmux holds the corpse under `remain-on-exit`, and that is
    //    NOT an idle shell either.
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &pane, "remain-on-exit", "on"])
            .0
    );
    assert!(rig.tmux(&["send-keys", "-t", &pane, "C-c"]).0);
    // The shell must own its own stdin again before `exit` is typed, or the
    // still-running child swallows the word and the pane never exits.
    assert!(
        rig.wait_until(&pane, is_shell),
        "the child should die before the shell is told to exit"
    );
    assert!(rig.tmux(&["send-keys", "-t", &pane, "exit", "Enter"]).0);
    let dead = (0..200)
        .find_map(|_| {
            let (_, flag) = rig.tmux(&["display-message", "-p", "-t", &pane, "#{pane_dead}"]);
            (flag.trim() == "1").then_some(()).or_else(|| {
                std::thread::sleep(Duration::from_millis(50));
                None
            })
        })
        .is_some();
    assert!(dead, "the pane should read as dead");
    let (dead_code, _, dead_err) = rig.run("_relaunch", &["w1"]);
    assert_eq!(dead_code, Some(1), "{dead_err}");
    assert!(
        dead_err.contains("is DEAD"),
        "a dead pane is its own refusal: {dead_err}"
    );
    assert!(
        gone != busy && busy != dead_err && gone != dead_err,
        "the three refusals are distinct"
    );
}

#[test]
fn a_seat_whose_recorded_tool_reads_as_a_shell_is_refused_with_the_gap_named() {
    // THE DEAD PROOF'S OWN REFUSAL. The pane sits at an idle shell and the
    // recorded tool is itself a shell name, so ae cannot tell the tool apart
    // from the pane's own shell and must NOT call that dead.
    let rig = Rig::new("gap");
    rig.seat_rows("worker.1", "w1", "opencode", "fish");
    let pane = rig.new_pane("worker.1", "w1");

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("cannot prove") && err.contains("'fish'"),
        "the refusal NAMES which gap left it unproven: {err}"
    );
    assert!(
        rig.wait_until(&pane, is_shell),
        "nothing was pasted into the pane"
    );
}

#[test]
fn a_pane_that_carries_no_slot_is_not_a_seat_and_is_refused() {
    // A monitor pane carries `@ae_agent` and no `@ae_slot`. It is not a seat,
    // and the refusal says so rather than reporting a missing meta row.
    let rig = Rig::new("monitor");
    // `exec` collapses tmux's `$SHELL -c` wrapper, which dash would otherwise
    // keep as the pane pid.
    let (ok, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "exec /bin/sh",
    ]);
    assert!(ok);
    let pane = pane.trim().to_owned();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "watchdog"])
            .0
    );

    let (code, _, err) = rig.run("_relaunch", &[&pane]);

    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("carries no ae slot"),
        "a non-seat pane is refused as one: {err}"
    );
}

#[test]
fn a_seat_of_another_session_is_refused_because_relaunch_is_own_session_only() {
    let rig = Rig::new("cross");
    // A REAL second session, with its own state directory under the same root,
    // so the target RESOLVES and the own-session check is what refuses it.
    let other = rig.scratch.join("sessions").join("rlother");
    assert!(std::fs::create_dir_all(&other).is_ok());
    assert!(
        // `exec` collapses tmux's `$SHELL -c` wrapper, which dash would
        // otherwise keep as the pane pid.
        rig.tmux(&["new-session", "-d", "-s", "rlother", "exec /bin/sh"])
            .0,
        "the second session starts"
    );
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-s", "-t", "rlother"],
        Instant::now() + SETUP_WAIT,
    );
    for (option, value) in [
        ("@ae_agent", "w9"),
        ("@ae_slot", "worker.1"),
        ("@ae_session", "rlother"),
    ] {
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &pane, option, value])
                .0
        );
    }

    let (code, _, err) = rig.run("_relaunch", &[&pane]);

    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("rlother") && err.contains("own session only"),
        "the refusal names the other session and the rule: {err}"
    );
}

#[test]
fn a_seat_whose_profile_is_gone_is_refused_before_anything_is_pasted() {
    let rig = Rig::new("noprofile");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    // The profile the seat records is no longer configured on this machine.
    assert!(
        std::fs::write(
            rig.scratch.join("config"),
            "[profiles]\n[workspace]\nmain = lead\n"
        )
        .is_ok()
    );

    let (code, _, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("fake-opencode") && err.contains("not configured"),
        "the refusal is the seat resolver's OWN named reason: {err}"
    );
    assert!(
        rig.wait_until(&pane, is_shell),
        "nothing was pasted into the pane"
    );
}

#[test]
fn a_refusal_before_the_paste_says_so_once_and_records_no_relaunch() {
    // The launch-attempt stamp is written BEFORE the paste and is CHECKED, so
    // its failure must read as what it is. A pre-paste refusal that fell into
    // the post-paste arm would print a second, contradicting line and leave an
    // event claiming the seat was touched.
    let rig = Rig::new("nostamp");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let before = rig.events();
    // `create_new` on the stamp's temp file cannot make it into a session
    // directory nothing may write to.
    assert!(set_mode(&rig.dir, 0o555).is_ok());

    let (code, _, err) = rig.run("_relaunch", &["w1"]);

    assert!(set_mode(&rig.dir, 0o755).is_ok());
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("launch attempt could not be recorded")
            && err.contains("nothing was relaunched"),
        "the stamp failure is the ONLY reason printed: {err}"
    );
    assert!(
        !err.contains("line pasted"),
        "nothing was pasted, so nothing may say it was: {err}"
    );
    assert_eq!(
        rig.events(),
        before,
        "an attempt that never reached the pane records no relaunch"
    );
    assert!(
        rig.wait_until(&pane, is_shell),
        "the pane was left at its shell"
    );
}

/// The one permission write these pins need, kept off `Rig` because nothing
/// else in the module changes a mode.
fn set_mode(dir: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))
}

#[test]
fn a_seat_whose_tool_changed_under_it_is_refused_by_the_run_it_pasted() {
    // The helper resolves the command and hands `_run` the snapshot, so `_run`
    // applies its OWN mismatch check in the pane. Exit 0 needs the seat's tool
    // running, and a `_run` that refuses and prints is not that.
    let rig = Rig::new("changed");
    rig.seat_rows("worker.1", "w1", "grok", "opencode");
    let pane = rig.new_pane("worker.1", "w1");

    let (code, _, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("tool not seen yet"),
        "the line pasted and no tool came up: {err}"
    );
    assert!(
        rig.tool_pid(&pane, "grok").is_none() && rig.tool_pid(&pane, "opencode").is_none(),
        "no tool was started"
    );
    assert!(
        rig.received().is_empty(),
        "no agent received anything: {:?}",
        rig.received()
    );
}

#[test]
fn a_relaunch_refuses_while_another_lifecycle_operation_holds_the_session() {
    let rig = Rig::new("locked");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let lock = rig
        .scratch
        .join("sessions")
        .join(".lifecycle.rllocked.lock");
    let held = ae::store::lock(&lock, Duration::ZERO).expect("the lifecycle lock is free");

    let (code, _, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("another lifecycle operation holds"),
        "the refusal names the contention: {err}"
    );
    assert!(
        rig.wait_until(&pane, is_shell),
        "nothing was pasted while the lock was held"
    );
    drop(held);
}

// ---- the capture floor ----------------------------------------------------

#[test]
fn a_retained_conversation_keeps_its_capture_floor_and_a_pending_one_gets_a_fresh_one() {
    // CASE 1: the recorded id passes its store probe, so the seat resumes the
    // SAME conversation — which was born under the floor already recorded, and
    // moving it would exclude that already-proved origin.
    let rig = Rig::new("floorkeep");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let meta = rig.dir.join("meta");
    let mut text = std::fs::read_to_string(&meta).unwrap_or_default();
    text.push_str("harness_session.worker.1=abc-123\ncapture_floor.worker.1=111\n");
    assert!(std::fs::write(&meta, text).is_ok());
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "opencode");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("exact"), "the conversation was resumed: {out}");
    assert_eq!(
        rig.meta_row("capture_floor.worker.1"),
        "111",
        "a retained conversation keeps the floor it was born under"
    );
    assert_eq!(rig.meta_row("harness_session.worker.1"), "abc-123");
}

#[test]
fn a_seat_with_no_usable_conversation_gets_a_fresh_floor_before_its_tool_starts() {
    // CASE 2: nothing to retain, so the floor is NOW — published before the
    // exec, so the capture cannot look further back than this seat's own life.
    let rig = Rig::new("floorfresh");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "opencode");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("fresh"), "no conversation was retained: {out}");
    assert!(
        rig.meta_row("capture_floor.worker.1")
            .parse::<i64>()
            .is_ok_and(|floor| floor > 0),
        "a real epoch was published: {:?}",
        rig.meta_row("capture_floor.worker.1")
    );
}

#[test]
fn a_conversation_that_dies_inside_run_moves_its_floor_forward_and_leaves_the_slot_pending() {
    // CASE 3, the one a pre-exec decision alone would get wrong: the id looked
    // probeable, so NO fresh floor was written — and then `_run`'s own store
    // probe failed and the seat took the fallback. The fallback itself
    // republishes the floor with that moment, still BEFORE the tool is exec'd
    // — the same pre-exec seat CASE 2's fresh floors already publish from, so
    // it cannot be too late by the same argument that makes CASE 2 safe. The
    // stale floor is the real hazard instead: many seats share one working
    // directory, so a tokenless scan from a predecessor-era floor could take a
    // NEIGHBOUR seat's conversation. The slot reads `pending`, which is
    // exactly what makes the post-start re-read schedule the capture.
    let rig = Rig::new("floorfall");
    rig.seat_rows("worker.1", "w1", "agy", "agy");
    let meta = rig.dir.join("meta");
    let mut text = std::fs::read_to_string(&meta).unwrap_or_default();
    text.push_str("harness_session.worker.1=abc-123\ncapture_floor.worker.1=111\n");
    assert!(std::fs::write(&meta, text).is_ok());
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "agy");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        out.contains("fresh"),
        "the recorded conversation did not survive its probe: {out}"
    );
    let floor: i64 = rig
        .meta_row("capture_floor.worker.1")
        .parse()
        .expect("the fallback republishes the floor as an epoch");
    assert!(
        floor > 111,
        "the floor moves forward past the abandoned era: {floor}"
    );
    assert!(
        floor <= ae::time::Timestamp::now().epoch(),
        "the floor is the fallback moment, never the future: {floor}"
    );
    assert_eq!(
        rig.meta_row("harness_session.worker.1"),
        "pending",
        "the slot reads pending, which is what schedules the capture"
    );
}

// ---- a worker that works in its own folder ---------------------------------

/// The one conversation of [`own_folder_seat`].
pub(crate) const OWN_ID: &str = "22222222-2222-4222-8222-222222222222";

/// A running Claude worker `scout` in its own folder, as `spawn --dir` records
/// it: beside the rig home and apart from the session's folder.
pub(crate) struct OwnFolderSeat {
    pub(crate) pane: String,
    pub(crate) folder: PathBuf,
    _root: super::cli::OwnedScratch,
}

/// The seat starts in `folder` on account `a`, and its conversation lies in
/// that folder's project only.
pub(crate) fn own_folder_seat(rig: &Rig, tag: &str) -> OwnFolderSeat {
    let root = super::cli::OwnedScratch::root("own", tag);
    assert!(std::fs::create_dir_all(root.path().join("tree")).is_ok());
    let real = |path: &Path| {
        std::fs::canonicalize(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
    };
    let folder = real(&root.path().join("tree"));
    let account = real(&rig.scratch).join("home-a");
    let meta = rig.dir.join("meta");
    rig.seat_rows("spawned.0", "scout", "claude-a", "claude");
    let rows = format!("{}work_dir.spawned.0={}\n", rig.meta(), folder.display());
    assert!(std::fs::write(&meta, rows).is_ok(), "the seat's folder");
    let pane = rig.new_pane("spawned.0", "scout");
    let enter = format!("cd '{}'", folder.display());
    assert!(rig.tmux(&["send-keys", "-t", &pane, &enter, "Enter"]).0);
    rig.start(&pane, "spawned.0", "claude");
    // Replaced, not appended: a row that appears twice reads as no value.
    let mut rows = String::new();
    for line in rig.meta().lines().filter(|line| {
        !line.starts_with("harness_session.spawned.0=")
            && !line.starts_with("config_home.spawned.0=")
    }) {
        let _ = writeln!(rows, "{line}");
    }
    let _ = writeln!(
        rows,
        "harness_session.spawned.0={OWN_ID}\nconfig_home.spawned.0={}",
        account.display()
    );
    assert!(std::fs::write(&meta, rows).is_ok(), "the seat's history");
    let project = account
        .join("projects")
        .join(ae::carry::project_key(&folder));
    assert!(std::fs::create_dir_all(&project).is_ok());
    let transcript = "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n";
    assert!(std::fs::write(project.join(format!("{OWN_ID}.jsonl")), transcript).is_ok());
    OwnFolderSeat {
        pane,
        folder,
        _root: root,
    }
}

/// The argv and the `cwd=` line of launch `number`, waited for. One launch spans
/// many lines, as its argv holds the instructions, and ends at its `cwd=` line.
pub(crate) fn launch_receipt(rig: &Rig, number: usize) -> (String, String) {
    let deadline = Instant::now() + PANE_WAIT;
    loop {
        let logged = whole_lines(rig.launched().into_bytes());
        let (mut argv, mut ended) = (String::new(), 0);
        for line in logged.lines() {
            if !line.starts_with("cwd=") {
                let _ = writeln!(argv, "{line}");
                continue;
            }
            ended += 1;
            if ended == number {
                return (argv, line.to_owned());
            }
            argv.clear();
        }
        assert!(
            Instant::now() < deadline,
            "launch {number} never logged: {logged}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_worker_with_its_own_folder_relaunches_there_on_the_same_conversation() {
    let rig = Rig::new("ownre");
    let seat = own_folder_seat(&rig, "ownre");
    rig.kill_tools(&seat.pane);
    assert!(
        rig.tmux(&["send-keys", "-t", &seat.pane, "cd /", "Enter"])
            .0
    );

    let (code, out, err) = rig.run("_relaunch", &["scout"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    let (argv, cwd) = launch_receipt(&rig, 2);
    assert_eq!(cwd, format!("cwd={}", seat.folder.display()), "{argv}");
    assert!(argv.contains(&format!("--resume {OWN_ID}")), "{argv}");
    assert!(!argv.contains("--session-id"), "{argv}");
    assert_eq!(rig.meta_row("harness_session.spawned.0"), OWN_ID);
}

// ---- what the pane is actually handed -------------------------------------

#[test]
fn a_half_typed_line_is_cleared_rather_than_run_together_with_the_launch_line() {
    // A shell prompt is not a modelled composer: nothing can verify the clear,
    // so the pin is the OUTCOME — the seat's tool starts, which it cannot do if
    // the pasted line were glued onto whatever was already typed.
    let rig = Rig::new("halftyped");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let evidence = rig.scratch.join("EXECUTED");
    assert!(
        rig.tmux(&[
            "send-keys",
            "-t",
            &pane,
            &format!("touch {}", evidence.display()),
        ])
        .0,
        "plant a half-typed line"
    );
    // MID-LINE, not at either end: `C-u` alone would leave everything right of
    // the cursor for the paste to run.
    for _ in 0..3 {
        assert!(rig.tmux(&["send-keys", "-t", &pane, "Left"]).0);
    }

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "the seat's tool started, so the launch line reached the shell intact"
    );
    assert!(
        !evidence.exists(),
        "the half-typed line was cleared, not executed"
    );
}

#[test]
fn a_shell_that_wandered_off_resumes_the_seat_in_its_recorded_working_copy() {
    // `pane_line`'s directory is the STATE dir and `_run` never chdirs, so
    // without the restore the agent would come back wherever the shell was
    // left standing.
    let rig = Rig::new("wandered");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    assert!(rig.tmux(&["send-keys", "-t", &pane, "cd /", "Enter"]).0);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    let recorded = rig.meta_row("work_dir");
    let logged = rig.launched();
    assert!(
        logged
            .lines()
            .rev()
            .any(|line| line == format!("cwd={recorded}")),
        "the tool came back in {recorded}, log was: {logged}"
    );
}

#[test]
fn a_launch_turn_that_never_lands_fails_the_relaunch_and_names_the_preserved_text() {
    // Codex is the one adapter whose resumed seat is handed its first turn by
    // PASTE, and this fake never draws an input box a delivery can prove ready.
    // The turn is preserved and the relaunch does NOT claim success.
    let rig = Rig::new("undelivered");
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "codex");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("undelivered"),
        "the failure prints the turn's own state word: {err}"
    );
    // "undelivered" also covers a turn staged unsent in the box, so the verb's
    // own line never says to send it again unread.
    let verdict = err
        .lines()
        .find(|line| line.starts_with("Error: relaunched w1 "))
        .unwrap_or_else(|| panic!("no verdict line: {err}"));
    assert!(
        verdict.ends_with(
            " — the turn never landed or is unconfirmed; look at the pane first, \
             re-send it only if the text is not there."
        ),
        "{verdict}"
    );
    assert!(
        rig.dir.join("undelivered.launch-worker.1.txt").exists(),
        "the text the seat never received is preserved"
    );
    assert!(
        rig.tool_pid(&pane, "codex").is_some(),
        "the tool DID come up — it is the turn that failed, and nothing is rolled back"
    );
}

/// The whole lines of `bytes`: everything through the last newline, decoded
/// strictly. Whole lines that are not UTF-8 are a broken journal, never a
/// line still being written.
fn whole_lines(mut bytes: Vec<u8>) -> String {
    let whole = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    bytes.truncate(whole);
    String::from_utf8(bytes)
        .unwrap_or_else(|why| panic!("the whole lines of a journal are UTF-8: {why}"))
}

#[test]
fn a_read_that_ends_inside_a_line_keeps_only_the_whole_lines_before_it() {
    let whole = "{\"summary\":\"a \u{2014} b\"}\n";
    let em_dash = "\u{2014}".as_bytes();
    let mut torn = whole.as_bytes().to_vec();
    torn.extend_from_slice(b"{\"summary\":\"c ");
    torn.extend_from_slice(em_dash.get(..2).unwrap_or_default());
    assert_eq!(whole_lines(torn), whole);
    assert_eq!(whole_lines(whole.as_bytes().to_vec()), whole);
    assert_eq!(whole_lines(b"{\"no newline\":".to_vec()), "");
    assert_eq!(whole_lines(Vec::new()), "");
}

// ---- a refusal names the command that helps, or none (B7) ------------------

const B7_HOME: &str = "0199c0de-b701-4890-abcd-ef0123456789";
const B7_KEEP: &str = "0199c0de-b702-4890-abcd-ef0123456789";
const B7_VERBS: [&[&str]; 4] = [
    &["_send", "w1", "hello"],
    &["_peek", "w1"],
    &["_interrupt", "w1", "hello"],
    &["_relaunch", "w1"],
];
/// The real tmux, but a successful listing is empty, torn or missing the panes of one session.
const B7_SHIM: &str = r#"#!/bin/sh
case " $* " in
*" list-panes "*|*" list-sessions "*) ;;
*) exec "$B7_TMUX" "$@" ;;
esac
out=$("$B7_TMUX" "$@"); code=$?
[ "$code" -eq 0 ] || { [ -z "$out" ] || printf '%s\n' "$out"; exit "$code"; }
printf '%s\n' "$B7_MODE" >>"$B7_LOG"
if [ "$B7_MODE" = missing ]; then
    printf '%s\n' "$out" | sed '/|mine|/d'
    exit
fi
[ "$B7_MODE" = empty ] || printf '%s\n%%' "$out"
"#;

impl Rig {
    /// Two sessions of one home and server, each with one uuid in its record and on tmux, as a
    /// launch leaves them. The second, `keep`, ends with the first.
    fn b7(tag: &str) -> (Self, std::mem::ManuallyDrop<Self>) {
        Self::b7_pair(Self::new(tag))
    }

    fn b7_pair(rig: Self) -> (Self, std::mem::ManuallyDrop<Self>) {
        let new = ["new-session", "-d", "-P", "-F", "#{pane_id}", "-s", "keep"];
        let (made, pane) = rig.tmux(&[&new[..], &["exec /bin/sh"]].concat());
        let keep = std::mem::ManuallyDrop::new(Self {
            scratch: rig.scratch.clone(),
            sock: rig.sock.clone(),
            dir: rig.scratch.join("sessions").join("keep"),
            session: "keep".to_owned(),
            main_pane: pane.trim().to_owned(),
        });
        assert!(made && std::fs::create_dir_all(&keep.dir).is_ok(), "SETUP");
        for (option, value) in [("@ae_slot", "main"), ("@ae_agent", "lead")] {
            let set = ["set-option", "-p", "-t", &keep.main_pane, option, value];
            assert!(rig.tmux(&set).0, "SETUP: {option} in keep");
        }
        let named = format!("session={}\n", rig.session);
        let meta = rig.meta().replace(&rig.main_pane, &keep.main_pane);
        let meta = meta.replace(&named, "session=keep\n");
        keep.b7_record(&format!("{meta}session_id={B7_KEEP}\n"));
        keep.b7_stamp("keep", B7_KEEP);
        rig.b7_record(&format!("{}session_id={B7_HOME}\n", rig.meta()));
        rig.b7_stamp(&rig.session, B7_HOME);
        (rig, keep)
    }

    fn b7_record(&self, meta: &str) {
        let made = std::fs::write(self.dir.join("meta"), meta);
        assert!(made.is_ok(), "SETUP: the record of {}", self.session);
    }

    fn b7_stamp(&self, session: &str, uuid: &str) {
        let set = ["set-option", "-t", session, "@ae_session_uuid", uuid];
        assert!(self.tmux(&set).0, "SETUP: the uuid of {session}");
        let shown = self.tmux(&["show-options", "-v", "-t", session, "@ae_session_uuid"]);
        assert_eq!(shown, (true, format!("{uuid}\n")), "SETUP: {session}");
    }

    /// What a helper of this session says when it refuses, run in the pane `reader` or by a person
    /// outside tmux. It refuses with exit 1 before it stores a body.
    #[track_caller]
    fn b7_refused(&self, reader: Option<&str>, words: &[&str], env: &[(&str, String)]) -> String {
        let mut run = ae();
        run.env("AE_HOME", &self.scratch)
            .env_remove("AE_SENDER_OVERRIDE");
        if let Some(pane) = reader {
            run.env("TMUX", format!("{},0,0", self.sock.display()));
            run.env("TMUX_PANE", pane);
        }
        for (key, value) in env {
            run.env(key, value);
        }
        let out = run.arg(words[0]).arg(&self.dir).args(&words[1..]).output();
        let out = out.unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        let refused = out.status.code() == Some(1) && out.stdout.is_empty();
        let stored = self.dir.join("messages").exists();
        assert!(refused && !stored, "CONTROL: {words:?}: {stored} {out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// Whether `said` names the relaunch helper of exactly this session by its full path, bare or quoted.
    fn b7_names_helper(&self, said: &str) -> bool {
        let bare = ("/relaunch w1", &[' ', '`', '\n'][..]);
        let quoted = ("/relaunch' w1", &['\''][..]);
        [bare, quoted].into_iter().any(|(end, before)| {
            let (head, _) = said.split_once(end).unwrap_or_default();
            let path = Path::new(head.rsplit(before).next().unwrap_or_default());
            path.is_absolute() && path.canonicalize().ok() == self.dir.canonicalize().ok()
        })
    }

    /// `peek` and `send` to `w1` say `line` as before, `send` with `roster`: what else they say.
    fn b7_changed(&self, line: &str, roster: &str, env: &[(&str, String)]) -> Vec<String> {
        let sent = format!("{line}{roster}\nae: Nothing pasted. ae queued nothing.\n");
        let mut wrong = Vec::new();
        for (words, old) in [(B7_VERBS[1], format!("{line}\n")), (B7_VERBS[0], sent)] {
            let said = self.b7_refused(None, words, env);
            if said != old {
                wrong.push(format!("{}: {said}", words[0]));
            }
        }
        wrong
    }
}

/// Row 7, red before the product. A person gets the short form, a proven seat the helper of the
/// TARGET session. No key is typed and nothing is recorded.
#[test]
fn b7_a_dead_seat_names_its_relaunch() {
    let (rig, keep) = Rig::b7("b7dead");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let before = rig.events();
    let mut wrong = Vec::new();
    for reader in [None, Some(&rig.main_pane), Some(&keep.main_pane)] {
        for verb in ["_send", "_interrupt"] {
            let words = [verb, "--cross-session", "w1", "would execute"];
            let said = rig.b7_refused(reader.map(String::as_str), &words, &[]);
            let shell = said.contains("REFUSED — target pane is a shell");
            assert!(shell, "CONTROL: {reader:?}, {verb}: {said}");
            let typed = rig.capture(&pane).contains("would");
            assert!(!typed && rig.events() == before, "CONTROL: {verb}");
            let named = said.contains("ae @rlb7dead relaunch w1");
            if (named, rig.b7_names_helper(&said)) != (reader.is_none(), reader.is_some()) {
                wrong.push(format!("{reader:?}, {verb}: {said}"));
            }
        }
    }
    assert!(wrong.is_empty(), "the way back is missing: {wrong:#?}");
}

/// Row 7, red before the product. The stop costs every tool, so this comes first. The live sibling
/// with the same slot and name is no reason for silence.
#[test]
fn b7_a_closed_pane_names_the_way_back() {
    let (rig, keep) = Rig::b7("b7shut");
    let sibling = keep.seat("worker.1", "w1", "opencode");
    let pane = rig.seat("worker.1", "w1", "opencode");
    assert!(rig.tmux(&["kill-pane", "-t", &pane]).0, "SETUP: it closes");
    let stamps = "#{session_name}|#{pane_id}|#{@ae_slot}|#{@ae_agent}";
    let (_, panes) = rig.tmux(&["list-panes", "-a", "-F", stamps]);
    let left = panes.lines().filter(|row| row.ends_with("|worker.1|w1"));
    let want = format!("keep|{sibling}|worker.1|w1");
    assert_eq!(left.collect::<Vec<_>>(), [want], "SETUP: only the sibling");
    let mut wrong = Vec::new();
    for words in B7_VERBS {
        let said = rig.b7_refused(None, words, &[]);
        let at = ["ends every tool", "ae stop rlb7shut", "ae rlb7shut"].map(|word| said.find(word));
        let ordered = at[0].is_some() && at[0] < at[1] && at[1] < at[2];
        if !ordered || !said.contains("closed") {
            wrong.push(format!("{}: {said}", words[0]));
        }
    }
    assert!(wrong.is_empty(), "the way back is missing: {wrong:#?}");
}

/// Row 10, red before the product: while another session keeps the server, then after its end, as
/// in the report. A retry does not help, and there is nothing to stop.
#[test]
fn b7_a_stopped_session_names_its_start() {
    use std::os::unix::fs::FileTypeExt as _;
    let (rig, keep) = Rig::b7("b7stop");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    assert!(rig.tmux(&["kill-session", "-t", "=rlb7stop"]).0, "SETUP");
    let listing = ["list-sessions", "-F", "#{session_name}"];
    assert_eq!(rig.tmux(&listing), (true, "keep\n".to_owned()), "SETUP");
    let mut wrong = Vec::new();
    let mut judge = |from: &Rig, calls: &[&[&str]]| {
        for words in calls {
            let said = from.b7_refused(None, words, &[]);
            let helps = said.contains("stopped") && said.contains("ae rlb7stop");
            if !helps || said.contains("retry") || said.contains("ae stop") {
                wrong.push(format!("{words:?}: {said}"));
            }
        }
    };
    let focus = || {
        let said = rig.b7_refused(None, &["_focus", "w1"], &[]);
        assert_eq!(
            said.trim_end(),
            "Error: session 'rlb7stop' is stopped. Run ae rlb7stop",
            "{said}"
        );
    };
    focus();
    judge(&rig, &B7_VERBS);
    let send = ["_send", "--cross-session", "@rlb7stop:w1", "hello"];
    judge(&keep, &[&["_peek", "@rlb7stop:w1"], &send]);
    let ask = ["_ask", "--cross-session", "@rlb7stop:w1", "ready?"];
    let said = keep.b7_refused(Some(&keep.main_pane), &ask, &[]);
    assert!(
        said.contains("session 'rlb7stop' is stopped. Run ae rlb7stop"),
        "{said}"
    );
    assert!(rig.tmux(&["kill-server"]).0, "SETUP: the server ends");
    let gone = format!("no server running on {}\n", rig.sock.display());
    let ask = ["-S", &rig.sock.display().to_string(), "list-sessions"].map(str::to_owned);
    super::support::evidence("a server that is gone", || {
        let read = super::phase2::capture_tmux(&ask, &rig.scratch);
        let said = !read.succeeded && read.stdout.is_empty() && read.stderr == gone;
        said.then_some(()).ok_or_else(|| format!("{read:?}"))
    });
    let node = std::fs::symlink_metadata(&rig.sock);
    assert!(node.is_ok_and(|node| node.file_type().is_socket()), "SETUP");
    focus();
    judge(&rig, &B7_VERBS);
    assert!(wrong.is_empty(), "the way back is missing: {wrong:#?}");
}

// A stopped session and a closed pane share the census. Check the live case first so
// the same neighbours must support both conclusions, including the cost of a stop.
fn stopwords_check(rig: &Rig, keep: &Rig, env: &[(&str, String)]) {
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let session = &rig.session;
    let mut wrong = Vec::new();
    let closed = format!("pane of w1 is closed. A stop ends every tool in {session}");
    for words in [B7_VERBS[0], B7_VERBS[1]] {
        let said = rig.b7_refused(None, words, env);
        if !said.contains(&closed) {
            wrong.push(format!("{words:?}: {said}"));
        }
    }
    assert!(rig.tmux(&["kill-session", "-t", session]).0, "SETUP");
    let stopped = format!("session '{session}' is stopped. Run ae {session}");
    let target = format!("@{session}:w1");
    let ask = ["_ask", "--cross-session", &target, "ready?"];
    for (from, pane, words) in [
        (rig, None, &["_focus", "w1"][..]),
        (keep, None, &["_peek", &target][..]),
        (keep, None, &["_send", "--cross-session", &target, "hi"][..]),
        (keep, Some(keep.main_pane.as_str()), &ask[..]),
    ] {
        let said = from.b7_refused(pane, words, env);
        if !said.contains(&stopped) || said.contains("ae stop ") {
            wrong.push(format!("{words:?}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn stopwords_one_server_by_socket_and_by_name() {
    use std::os::unix::fs::DirBuilderExt as _;
    let tmp = super::cli::OwnedScratch::root("rl", "wnsock");
    let private = |root: &Path| {
        let socket = super::cli::named_tmux_socket(root, "ae");
        let folder = socket.parent().unwrap_or(root);
        let made = std::fs::DirBuilder::new().mode(0o700).create(folder);
        assert!(made.is_ok(), "{made:?}");
        socket
    };
    let (rig, keep) = Rig::b7_pair(Rig::on_server("words", Some(private(&tmp))));
    let old = format!("socket\ntmux_server={}", rig.sock.display());
    let named = "name\ntmux_server=ae";
    keep.b7_record(&keep.meta().replace(&old, named));
    assert_eq!(keep.meta_row("tmux_server_kind"), "name");
    let env = [("TMUX_TMPDIR", tmp.display().to_string())];
    stopwords_check(&rig, &keep, &env);
    // The basename still matches when the name now points elsewhere.
    let _other = Rig::on_server("wother", Some(private(&rig.scratch)));
    let moved = [("TMUX_TMPDIR", rig.scratch.display().to_string())];
    stopwords_unsure(&rig, &moved);
    // A space at the end of the socket path also distinguishes two live servers.
    let _space = Rig::on_server("wspace", Some(rig.sock.with_file_name("ae ")));
    rig.b7_record(&rig.meta().replace(&old, named));
    keep.b7_record(&keep.meta().replace(named, &format!("{old} ")));
    stopwords_unsure(&rig, &env);
}

fn stopwords_unsure(rig: &Rig, env: &[(&str, String)]) {
    let said = rig.b7_refused(None, B7_VERBS[1], env);
    let name = &rig.session;
    let old = format!("Error: agent roster unreadable in session '{name}' — retry");
    assert_eq!(said.trim_end(), old);
}

#[test]
fn stopwords_service_sessions_have_no_seat_stamps() {
    stopwords_beside("ae-telegram");
    stopwords_beside("ae-web");
    stopwords_beside("ae-teams");
}

#[test]
fn stopwords_a_persons_other_session_needs_no_record() {
    stopwords_beside("mine");
}

fn stopwords_beside(name: &str) {
    let (rig, keep) = Rig::b7(name);
    let new = ["new-session", "-d", "-s", name, "exec /bin/sh"];
    assert!(rig.tmux(&new).0, "{name}");
    if name == "ae-teams" {
        rig.b7_stamp(name, &B7_HOME.replace("b701", "b703"));
    }
    stopwords_check(&rig, &keep, &[]);
}

#[test]
fn stopwords_a_renamed_session_keeps_its_uuid_even_without_seat_stamps() {
    let (rig, _keep) = Rig::b7("wrename");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    for key in ["@ae_slot", "@ae_agent"] {
        let clear = ["set-option", "-pu", "-t", &rig.main_pane, key];
        assert!(rig.tmux(&clear).0, "{key}");
    }
    assert!(rig.tmux(&["rename-session", "-t", &rig.session, "mine"]).0);
    let row = "#{@ae_session_uuid}|#{@ae_slot}|#{@ae_agent}";
    assert_eq!(rig.pane_fact(&rig.main_pane, row), format!("{B7_HOME}||"));
    stopwords_unsure(&rig, &[]);
}

#[test]
fn stopwords_a_service_name_cannot_excuse_an_unowned_seat() {
    let (rig, _keep) = Rig::b7("wseat");
    let pane = rig.new_pane("worker.1", "w1");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    assert!(rig.tmux(&["new-session", "-d", "-s", "ae-telegram"]).0);
    let away = ["move-window", "-d", "-s", &pane, "-t", "=ae-telegram:"];
    assert!(rig.tmux(&away).0);
    assert!(rig.tmux(&["kill-session", "-t", &rig.session]).0);
    let row = "#{session_name}|#{@ae_slot}|#{@ae_agent}";
    assert_eq!(rig.pane_fact(&pane, row), "ae-telegram|worker.1|w1");
    stopwords_unsure(&rig, &[]);
}

#[test]
fn waitname_a_dead_namesake_in_a_private_directory_proves_nothing() {
    let rig = Rig::new("wnlast");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let socket = format!(
        "tmux_server_kind=socket\ntmux_server={}",
        rig.sock.display()
    );
    let named = "tmux_server_kind=name\ntmux_server=ae";
    let meta = rig.meta().replace(&socket, named);
    rig.b7_record(&format!("{meta}session_id={B7_HOME}\n"));
    assert_eq!(rig.meta_row("tmux_server_kind"), "name");
    // A cold launch uses -L ae. End only the server in this rig's private directory.
    let server = super::cli::helper_by_name("tmux")
        .env("TMUX_TMPDIR", &rig.scratch)
        .args([
            "-L",
            "ae",
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{socket_path}",
            "-s",
            &rig.session,
        ])
        .output()
        .expect("private named server");
    assert!(server.status.success(), "{server:?}");
    let path = String::from_utf8_lossy(&server.stdout);
    let path = Path::new(path.trim());
    assert_eq!(
        path.parent()
            .and_then(Path::parent)
            .and_then(|p| p.canonicalize().ok()),
        rig.scratch.canonicalize().ok(),
        "private named socket {path:?}"
    );
    let path = path.to_str().expect("private socket");
    let stop = ["-S", path, "kill-server"].map(str::to_owned);
    assert!(run_tmux(&stop, &rig.scratch).0, "end the private server");
    let ask = ["-S", path, "list-sessions"].map(str::to_owned);
    super::support::evidence("the named server exited", || {
        let read = super::phase2::capture_tmux(&ask, &rig.scratch);
        let gone = !read.succeeded && read.stderr == format!("no server running on {path}\n");
        gone.then_some(()).ok_or_else(|| format!("{read:?}"))
    });
    let env = [("TMUX_TMPDIR", rig.scratch.display().to_string())];
    // Another directory can still hold the live server with exactly this name.
    let line = "Error: agent roster unreadable in session 'rlwnlast' — retry";
    let wrong = rig.b7_changed(line, "", &env);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let said = rig.b7_refused(None, &["_focus", "w1"], &env);
    assert_eq!(said.trim_end(), line);
}

/// Green before and after: a missing proof changes no byte. A boot time alone proves nothing: the
/// server behind the unlinked socket still runs.
#[test]
fn b7_an_unproved_state_names_no_command() {
    let (mut rig, _keep) = Rig::b7("b7none");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let closed = "Error: agent 'w1' not found in session 'rlb7none'";
    let unread = "Error: agent roster unreadable in session 'rlb7none' — retry";
    let lead = "; its roster is lead";
    for (target, line) in [
        ("wx", "Error: agent 'wx' not found in session 'rlb7none'\n"),
        ("@nosuch:w1", "Error: session 'nosuch' not found\n"),
        ("%987", "Error: could not capture pane %987 of '%987'\n"),
    ] {
        assert_eq!(rig.b7_refused(None, &["_peek", target], &[]), line);
    }
    rig.b7_stamp("rlb7none", &B7_HOME.replace("b701", "b703"));
    let mut wrong = rig.b7_changed(closed, lead, &[]);
    let unset = ["set-option", "-u", "-t", &rig.session, "@ae_session_uuid"];
    assert!(rig.tmux(&unset).0, "SETUP: no uuid");
    wrong.extend(rig.b7_changed(closed, lead, &[]));
    rig.b7_stamp(&rig.session, B7_HOME);
    let whole = rig.meta() + "launch_time.main=1700000000\n";
    rig.b7_record(&format!("{whole}session_id={B7_HOME}\n"));
    wrong.extend(rig.b7_changed(closed, lead, &[]));
    rig.b7_record(&whole);
    let boot = [("AE_TEST_BOOT_TIME", "1700003600".to_owned())];
    let (home, away) = (rig.sock.clone(), rig.scratch.join("away"));
    assert!(std::fs::rename(&home, &away).is_ok(), "SETUP: unlinked");
    // The rig ends its server here if a check panics. The helper reads the record, not this.
    rig.sock.clone_from(&away);
    let unlinked = rig.b7_changed(unread, "", &boot);
    let focus = rig.b7_refused(None, &["_focus", "w1"], &boot);
    assert_eq!(focus.trim_end(), unread, "a live unlinked server: {focus}");
    assert!(std::fs::rename(&away, &home).is_ok(), "SETUP: back");
    rig.sock = home;
    let old = ["has-session", "-t", "=rlb7none"];
    assert!(rig.tmux(&old).0, "SETUP: the server ran all the time");
    wrong.extend(unlinked);
    let rename = ["rename-session", "-t", "=rlb7none", "elsewhere"];
    assert!(rig.tmux(&rename).0, "SETUP: renamed");
    assert!(!rig.tmux(&old).0, "SETUP: the old name is gone");
    let now = rig.pane_fact(&rig.main_pane, "#{session_name}|#{@ae_session_uuid}");
    assert_eq!(now, format!("elsewhere|{B7_HOME}"), "SETUP");
    wrong.extend(rig.b7_changed(unread, "", &[]));
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

/// Green before and after: the tool of `w1` runs all the time, wherever its pane stands and
/// whichever stamp it lost, so no stop may be named.
#[test]
fn b7_a_seat_that_may_live_elsewhere_names_no_stop() {
    let (rig, _keep) = Rig::b7("b7else");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let tool = rig.tool_pid(&pane, "opencode");
    let stamps = "#{session_name}|#{@ae_slot}|#{@ae_agent}";
    let clear = ["set-option", "-p", "-u", "-t", &pane, "@ae_agent"];
    let label = ["set-option", "-p", "-t", &pane, "@ae_agent", "w1"];
    let away = ["move-window", "-d", "-s", &pane, "-t", "=keep:"];
    let mut wrong = Vec::new();
    for (steps, stands) in [
        (vec![&clear[..]], "rlb7else|worker.1|"),
        (vec![&label[..], &away[..]], "keep|worker.1|w1"),
        (vec![&clear[..]], "keep|worker.1|"),
    ] {
        let done = steps.into_iter().all(|step| rig.tmux(step).0);
        let shown = rig.pane_fact(&pane, stamps);
        assert_eq!((done, shown.as_str()), (true, stands), "SETUP");
        let closed = "Error: agent 'w1' not found in session 'rlb7else'";
        wrong.extend(rig.b7_changed(closed, "; its roster is lead", &[]));
        let runs = tool.is_some() && rig.tool_pid(&pane, "opencode") == tool;
        assert!(runs, "SETUP: the tool runs on: {stands}");
    }
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

/// Green before and after: the session is gone, but a view of the app still holds its windows, so
/// the tool of `w1` runs. A start would open its conversation a second time.
#[test]
fn b7_a_leftover_view_names_no_command() {
    let (rig, keep) = Rig::b7("b7view");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let tool = rig.tool_pid(&pane, "opencode");
    let id = rig.pane_fact(&pane, "#{session_id}");
    let view = "=_aeview-1-1:";
    for step in [
        &["new-session", "-d", "-s", "_aeview-1-1", "-t", "=rlb7view"][..],
        &["set-option", "-t", view, "@ae_view_of", &id],
        &["set-option", "-t", view, "@ae_view_uuid", B7_HOME],
        &["kill-session", "-t", "=rlb7view"],
    ] {
        assert!(rig.tmux(step).0, "SETUP: {step:?}");
    }
    let row = "#{session_name}|#{@ae_agent}|#{@ae_session_uuid}|#{@ae_view_uuid}";
    let held = format!("_aeview-1-1|w1||{B7_HOME}");
    assert_eq!(rig.pane_fact(&pane, row), held, "SETUP: only the view");
    let gone = !rig.tmux(&["has-session", "-t", "=rlb7view"]).0;
    let unread = "Error: agent roster unreadable in session 'rlb7view' — retry";
    let mut wrong = rig.b7_changed(unread, "", &[]);
    let said = keep.b7_refused(None, &["_peek", "@rlb7view:w1"], &[]);
    let same = said == "Error: session 'rlb7view' not found\n";
    wrong.extend((!same).then_some(said));
    let runs = tool.is_some() && rig.tool_pid(&pane, "opencode") == tool;
    assert!(gone && runs, "SETUP: gone {gone}, the tool runs {runs}");
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

/// An empty or torn listing proves neither a closed pane nor a stopped session, though both are
/// true here. Red before the product: the old reader of a stopped session has no listing to damage.
#[test]
fn b7_a_damaged_listing_names_no_command() {
    use std::os::unix::fs::PermissionsExt as _;
    let (rig, _keep) = Rig::b7("b7torn");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let path = super::cli::shadowed_path();
    let real = std::env::split_paths(&path).find_map(|dir| dir.join("tmux").canonicalize().ok());
    let real = real.unwrap_or_else(|| panic!("SETUP: no tmux on {path}"));
    let bin = rig.scratch.join("shim");
    let shim = bin.join("tmux");
    let made = std::fs::create_dir_all(&bin)
        .and_then(|()| std::fs::write(&shim, B7_SHIM))
        .and_then(|()| std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)));
    assert!(made.is_ok(), "SETUP: the shim: {made:?}");
    crate::warm::script(&shim);
    let mut wrong = Vec::new();
    let closed = "Error: agent 'w1' not found in session 'rlb7torn'\n";
    let unread = "Error: agent roster unreadable in session 'rlb7torn' — retry\n";
    let log = rig.scratch.join("shim.log");
    // Even beside an ordinary session, absence needs a complete listing.
    assert!(rig.tmux(&["new-session", "-d", "-s", "mine"]).0);
    for (state, line) in [("closed", closed), ("stopped", unread)] {
        if state == "stopped" {
            assert!(rig.tmux(&["kill-session", "-t", "=rlb7torn"]).0, "SETUP");
        }
        for mode in ["empty", "torn", "missing"] {
            let _ = std::fs::remove_file(&log);
            let env = [
                ("PATH", format!("{}:{path}", bin.display())),
                ("B7_TMUX", real.display().to_string()),
                ("B7_MODE", mode.to_owned()),
                ("B7_LOG", log.display().to_string()),
            ];
            let said = rig.b7_refused(None, B7_VERBS[1], &env);
            assert!(log.exists(), "{state}, {mode}: no damaged listing: {said}");
            if said != line {
                wrong.push(said);
            }
        }
    }
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

/// Green before and after: both spellings that a refusal may name bring the seat back.
#[test]
fn b7_the_named_relaunch_works() {
    let (rig, _keep) = Rig::b7("b7back");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let link = rig.dir.join("relaunch");
    let made = std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), &link);
    assert!(made.is_ok(), "SETUP: the helper link: {made:?}");
    rig.kill_tools(&pane);
    let short = rig.run_top(&rig.main_pane, &["@rlb7back", "relaunch", "w1"]);
    assert_eq!(short.0, Some(0), "the short form: {short:?}");
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "in its own pane");
    assert_eq!(rig.run("_relaunch", &["w1"]).0, Some(1), "a live tool");
    rig.kill_tools(&pane);
    let path = super::cli::helper(&link)
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .arg("w1")
        .output();
    assert!(path.is_ok_and(|out| out.status.success()), "the full path");
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "in its own pane");
}

// ---- the panes that a launch opens beside the seats (B7) -------------------

impl Rig {
    /// The panes that each launch opens beside the seats, with its stamps: the events in the
    /// monitor window, the watchdog above them, and the chat as the first window.
    fn b7_beside(&self, uuid: &str) -> [String; 3] {
        let [last, first] = [":99", ":^"].map(|at| format!("={}{at}", self.session));
        let open = |words: &[&str]| {
            let tail = ["-P", "-F", "#{pane_id}", "exec cat"];
            let (made, pane) = self.tmux(&[words, &tail].concat());
            assert!(made, "SETUP: {words:?}");
            pane.trim().to_owned()
        };
        let events = open(&["new-window", "-d", "-n", "ae-monitor", "-t", &last]);
        let watchdog = open(&["split-window", "-d", "-v", "-b", "-t", &events]);
        let chat = open(&["new-window", "-d", "-b", "-n", "chat", "-t", &first]);
        for (scope, pane, option, value) in [
            ("-w", &events, "@ae_window_plumbing", "1"),
            ("-p", &events, "@ae_agent", "_events"),
            ("-p", &watchdog, "@ae_agent", "_watchdog"),
            ("-p", &chat, "@ae_console", uuid),
        ] {
            let set = ["set-option", scope, "-t", pane, option, value];
            assert!(self.tmux(&set).0, "SETUP: {set:?}");
        }
        let row = "#{window_name}|#{@ae_window_plumbing}|#{@ae_slot}|#{@ae_agent}|#{@ae_console}";
        let panes = [events, watchdog, chat];
        let shown = panes.each_ref().map(|pane| self.pane_fact(pane, row));
        let chat = format!("chat||||{uuid}");
        let want = ["ae-monitor|1||_events|", "ae-monitor|1||_watchdog|", &chat];
        assert_eq!(shown, want, "SETUP: the stamps of a launch");
        panes
    }
}

/// Red before the product. Both sessions have the panes that a launch opens, and `keep` has a seat
/// like the closed one. None of them is a reason for silence.
#[test]
fn b7_a_standard_session_names_each_way_back() {
    let (rig, keep) = Rig::b7("b7full");
    let dead = rig.seat("worker.1", "w1", "opencode");
    rig.seat_rows("worker.2", "w2", "opencode", "opencode");
    let _ = keep.seat("worker.2", "w2", "opencode");
    let _ = (rig.b7_beside(B7_HOME), keep.b7_beside(B7_KEEP));
    let mut wrong = Vec::new();
    for words in [&["_peek", "w2"][..], &["_send", "w2", "hello"]] {
        let said = rig.b7_refused(None, words, &[]);
        let at = ["ends every tool", "ae stop rlb7full", "ae rlb7full"].map(|word| said.find(word));
        if at[0].is_none() || at[0] >= at[1] || at[1] >= at[2] {
            wrong.push(format!("closed: {said}"));
        }
    }
    rig.kill_tools(&dead);
    let send = ["_send", "--cross-session", "w1", "would execute"];
    let person = rig.b7_refused(None, &send, &[]);
    if !person.contains("ae @rlb7full relaunch w1") {
        wrong.push(format!("dead, a person: {person}"));
    }
    let seat = rig.b7_refused(Some(&keep.main_pane), &send, &[]);
    if !rig.b7_names_helper(&seat) {
        wrong.push(format!("dead, a seat: {seat}"));
    }
    assert!(rig.tmux(&["kill-session", "-t", "=rlb7full"]).0, "SETUP");
    let said = rig.b7_refused(None, &["_peek", "w1"], &[]);
    if !said.contains("stopped") || !said.contains("ae rlb7full") {
        wrong.push(format!("stopped: {said}"));
    }
    assert!(wrong.is_empty(), "the way back is missing: {wrong:#?}");
}

/// Green before and after: a monitor pane with the slot of a seat, or a chat of another session,
/// may be a seat that lost its stamps.
#[test]
fn b7_a_false_pane_beside_the_seats_names_no_command() {
    let (rig, keep) = Rig::b7("b7false");
    rig.seat_rows("worker.1", "w1", "opencode", "opencode");
    let [events, _, chat] = rig.b7_beside(B7_HOME);
    let _ = keep.b7_beside(B7_KEEP);
    let closed = "Error: agent 'w1' not found in session 'rlb7false'";
    let mut wrong = Vec::new();
    for (pane, option, value, old) in [
        (&events, "@ae_slot", "worker.1", ""),
        (&events, "@ae_slot", "main", ""),
        (&chat, "@ae_console", B7_KEEP, B7_HOME),
    ] {
        let set = |to: &str| rig.tmux(&["set-option", "-p", "-t", pane, option, to]).0;
        let shown = set(value) && rig.pane_fact(pane, &format!("#{{{option}}}")) == value;
        assert!(shown, "SETUP: {option} {value}");
        wrong.extend(rig.b7_changed(closed, "; its roster is lead", &[]));
        assert!(set(old), "SETUP: {option} as before");
    }
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

/// Green before and after: `w1` moved to `keep`, which has a `w1` of its own. The record there
/// holds one such seat, so one of the two panes is the tool that a stop or a start would hit.
#[test]
fn b7_two_panes_of_one_sibling_seat_name_no_command() {
    let (rig, keep) = Rig::b7("b7twin");
    let own = keep.seat("worker.1", "w1", "opencode");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let tool = rig.tool_pid(&pane, "opencode");
    let away = ["move-window", "-d", "-s", &pane, "-t", "=keep:"];
    assert!(rig.tmux(&away).0, "SETUP: it moves");
    let row = "#{pane_id}|#{session_name}|#{@ae_slot}|#{@ae_agent}";
    let twins = [&own, &pane].map(|pane| rig.pane_fact(pane, row));
    let want = [&own, &pane].map(|pane| format!("{pane}|keep|worker.1|w1"));
    assert!(own != pane && twins == want, "SETUP: {twins:?}");
    let closed = "Error: agent 'w1' not found in session 'rlb7twin'";
    let mut wrong = rig.b7_changed(closed, "; its roster is lead", &[]);
    assert!(rig.tmux(&["kill-session", "-t", "=rlb7twin"]).0, "SETUP");
    let unread = "Error: agent roster unreadable in session 'rlb7twin' — retry";
    wrong.extend(rig.b7_changed(unread, "", &[]));
    let runs = tool.is_some() && rig.tool_pid(&pane, "opencode") == tool;
    assert!(runs, "SETUP: the tool of the moved pane runs on");
    assert!(wrong.is_empty(), "a guess, or another text: {wrong:#?}");
}

#[test]
fn cardgaps206_telegram_alone_supplies_the_doctor_publisher() {
    use std::os::unix::fs::DirBuilderExt as _;
    for own in [false, true] {
        let tmp = super::cli::OwnedScratch::root("rl", "cardtmp");
        let rig = Rig::new("cardtg");
        let config = rig.scratch.join("config");
        let settings = "[workspace]\nmain = lead\n[features]\ncards = on\n[cards]\nname = alpha\n\
                        repo = owner/cards\ninstances = alpha:12\nawake = 08:00-20:00\ngh = /nonexistent/gh\n";
        assert!(std::fs::write(&config, settings).is_ok());
        let doctor = || {
            let out = ae()
                .env("AE_HOME", &rig.scratch)
                .env("TMUX_TMPDIR", tmp.path())
                .arg("doctor")
                .output()
                .unwrap_or_else(|why| panic!("doctor: {why}"));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let before = doctor();
        assert!(
            before
                .lines()
                .any(|row| row.contains(" cards ") && row.contains("no running publisher found")),
            "{before}"
        );
        // The named server has no session record in the home that doctor reads.
        let named = if own {
            let socket = super::cli::named_tmux_socket(tmp.path(), "ae");
            assert!(
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(socket.parent().unwrap_or(tmp.path()))
                    .is_ok()
            );
            Some(Rig::on_server("cardown", Some(socket)))
        } else {
            None
        };
        let server = named.as_ref().unwrap_or(&rig);
        assert!(
            server
                .tmux(&["new-session", "-d", "-s", "ae-telegram", "sleep", "45"])
                .0
        );
        let after = doctor();
        assert!(
            after
                .lines()
                .any(|row| row.contains(" cards ") && row.ends_with("no confirmed own card yet")),
            "own={own}: {after}"
        );
    }
}
