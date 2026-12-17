//! Pane delivery against a REAL tmux server and a FAKE TUI.
//!
//! The rig is the point. `cli.rs` drives the core's composition and eventing
//! against panes that merely record; here the pane draws a modelled TUI's
//! input box, so the whole measured path runs for real: the bracketed paste,
//! the input sensor's occupancy reading, the deferral, the Enter and its
//! verification, and the oversize notice with its on-screen proof.
//!
//! The fake TUI is a perl script, and perl rather than a shell for one
//! measured reason: `pane_current_command` reports the INTERPRETER, and every
//! shell name is in the dead-pane guard's shell list, so a shell-scripted fake
//! would be read as a pane whose agent has died. The TOOL is chosen the way a
//! real session chooses it — `agent_bin.<slot>` in the meta, which
//! `ae_target_tool` reads first — so the script itself only has to draw the
//! right shape.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ae::deliver;
use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::tool::{Composed, InputModel};

use super::cli::ae;
use super::phase2::{TmuxOutput, capture_tmux, run_tmux};
use super::support::{PANE_WAIT, SETUP_WAIT, first_pane, is_shell, observe, pane_command};

mod chatq1_spec;
mod chatq2_spec;
mod d54_voice;
mod resubmit_classes;
#[allow(
    clippy::expect_used,
    clippy::format_collect,
    clippy::similar_names,
    reason = "the frozen resubmit acceptance spec keeps the bytes its author froze; a lint finding is not a reason to edit them"
)]
mod resubmit_spec;
mod web_fleet_spec;
#[allow(
    clippy::format_push_string,
    clippy::manual_assert,
    clippy::map_unwrap_or,
    reason = "the frozen image-paste wire spec keeps the bytes nav froze; a lint finding is not a reason to edit them"
)]
mod web_paste_spec;
mod web_send_spec;
mod web_smoke;

/// A wait on ONE local effect: a first draw, a listed client, a sensor reading.
/// The evidence ends the wait the moment it exists, so the bound only ends a
/// fixture that never produces it, and a host under load never reaches it (#234).
const WITNESS_WAIT: Duration = Duration::from_mins(1);

/// A wait on a run's own progress: the `ae compact` child writing its ledger
/// records, the fake's frame, the child's exit. Generous because every step of
/// the run spawns tmux, and on a loaded host each spawn takes seconds (#234).
/// A fixture that never produces its evidence fails after this long.
const RUN_WAIT: Duration = Duration::from_mins(5);

/// Poll `read` every 50 ms until it yields evidence or `within` has passed:
/// `None` at the deadline. The bound is an `Instant`, never an iteration count,
/// so a slow read cannot shrink or stretch it.
fn await_evidence<T>(within: Duration, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + within;
    loop {
        if let Some(found) = read() {
            return Some(found);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The fake TUI.
pub(super) const FAKE_TUI: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($out, $enters, $cols, $kind, $marker_secs, $mode, $control) = @ARGV;
$cols ||= 400;
$marker_secs ||= 0;
$mode ||= '';
my $busy_spec = $mode eq 'codex-busy-spec';
$mode = 'frame' if $busy_spec;
my $resubmit = $mode eq 'resubmit-frame';
if ($resubmit) {
    $0 = $kind;  # The host process table names this one measured tool.
    $mode = 'frame';
}
system("stty raw -echo 2>/dev/null");
# RAW, deliberately: the staged bytes come off STDIN already UTF-8, so an
# encoding layer would re-encode each byte and the box would show mojibake —
# which the notice proof compares byte for byte and would rightly reject.
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
my $border = "\xe2\x94\x80" x $cols;              # U+2500, as bytes
my $ornament = ($kind eq 'codex') ? "\xe2\x80\xba" : "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
my $started = time();
# `compact`: Claude's frame, borders on both sides of the box and its footer
# rows below; the row above the box is whatever the control file last said.
my $above = "fake tui transcript";
my $wire;
my $frame_changed = '';
if ($mode eq 'frame') {
    open($wire, '>>', "$out.wire") or die;
    binmode($wire, ':raw');
}
sub record_wire {
    my ($bytes) = @_;
    return unless $mode eq 'frame';
    syswrite($wire, $bytes);
    if ($frame_changed ne '') {
        open(my $history, '>>', "$control.transitions") or die;
        print $history "app-key\n";
        close($history);
    }
}
sub transition_frame {
    my ($when, $draft) = @_;
    return unless $mode eq 'frame' && open(my $next, '<', "$control.$when");
    binmode($next, ':raw');
    local $/;
    my $screen = <$next>;
    close($next);
    open(my $current, '>', $control) or die;
    binmode($current, ':raw');
    print $current $screen;
    close($current);
    unlink("$control.$when") or die;
    if ($busy_spec && $when eq 'onpaste' && open(my $where, '<:raw', "$control.onpaste-rollout")) {
        my $file = <$where>;
        close($where) or die;
        open(my $value, '<:raw', "$control.onpaste-row") or die;
        my $row = <$value>;
        close($value) or die;
        open(my $rollout, '>>:raw', $file) or die;
        print $rollout "$row\n";
        close($rollout) or die;
    }
    draw($busy_spec || -e "$control.show-overview-paste" ? ($draft // '') : '');
    $frame_changed = $when;
    open(my $history, '>>', "$control.transitions") or die;
    print $history "$when\n";
    close($history);
    return 1;
}
sub draw_claude {
    my ($content) = @_;
    print "\e[H\e[2J$above\r\n$border\r\n$ornament$nbsp$content\r\n$border\r\n";
    print "\xf0\x9f\xa7\xa0 fake context\r\n\xe2\x8f\xb5\xe2\x8f\xb5 bypass permissions on\r\n";
}
sub markers {
    # The measured NOT-ready rows, at COLUMN 0, as the TUI draws them.
    print "\e[H\e[2J";
    print "\xe2\x94\x82 model:       loading   /model to change \xe2\x94\x82\r\n";
    print "\xe2\x80\xa2 Starting MCP servers (0/7): fake\r\n";
}
sub draw {
    my ($content) = @_;
    $content =~ s/[\r\n]/ /g;
    if ($mode eq 'frame') {
        open(my $frame, '<', $control) or die;
        binmode($frame, ':raw');
        local $/;
        my $screen = <$frame>;
        close($frame);
        $screen =~ s/[ \t\r\n]+\z//;
        if ($content ne '' && -e "$control.show-overview-paste") {
            my $paste = $_[0];
            $paste =~ s/\n/\n  /g;
            $screen =~ s/^(\xe2\x9d\xaf(?:\xc2\xa0| )*)$/$1$paste/m
                or die "expected an empty Claude composer in the fixture frame";
        }
        if ($busy_spec && $content ne '') {
            my @lines = split /\n/, $_[0], -1;
            my $drawn = shift @lines;
            $drawn .= "\n  " . $_ for @lines;
            if ($screen =~ s/^(\e\[1m\e\[39m\xe2\x80\xba\e\[0m )\e\[2mAsk Codex to do anything\e\[0m$/$1$drawn/m) {
                # Codex draws this hint only while the turn runs and the box holds text.
                $screen =~ s/^  \e\[1m\xe2\x86\x90.*for shortcuts(?:[ \t].*)?$/  \e[1mtab\e[0m to queue message/m;
            }
        }
        $screen =~ s/\r?\n/\r\n/g;
        print "\e[H\e[2J$screen";
        return;
    }
    return draw_claude($content) if $mode eq 'compact';
    print "\e[H\e[2J";
    print "fake tui transcript\r\n";
    if ($mode eq 'unwrapped' && length($content) > 90) {
        # A wrap the notice proof cannot rejoin: the continuation row carries
        # no two-space indent, so the strict proof fails while every cell of
        # the pointer is still in the box.
        print "\e[1m$ornament\e[0m$nbsp" . substr($content, 0, 90) . "\r\n" . substr($content, 90) . "\r\n";
    } else {
        print "\e[1m$ornament\e[0m$nbsp$content\r\n";
    }
    if ($kind eq 'codex') { print "\r\n"; } else { print "$border\r\n"; }
    print "  fake-model  ~/x\r\n";
}
sub draw_queued {
    print "\e[H\e[2J";
    print "fake tui transcript\r\n";
    # The hint as claude 2.1.330 draws it: the cursor cell, then a dim run.
    print "\e[39m$ornament$nbsp\e[7mP\e[0;2mress up to edit queued messages\e[0m\r\n";
    print "$border\r\n";
    print "  fake-model  ~/x\r\n";
}
my $buf = ($mode =~ /^staged/) ? "[Pasted Content 42 chars]" : "";
my $pasting = 0;
my $stalled = 0;
my $human_done = 0;
my $voice_spaces = 0;
$marker_secs > 0 ? markers() : draw($buf);
system('tmux', 'wait-for', '-S', "$control.ready") if $mode eq 'frame';
if ($control) {
    open(my $drawn, '>>', "$control.drawn") or die;
    print $drawn "$$\n";
    close($drawn);
}
my $ch;
while (1) {
    if ($resubmit && open(my $draft, '<:raw', "$control.replace")) {
        local $/;
        $buf = <$draft> // '';
        close $draft;
        unlink("$control.replace") or die;
        draw($buf);
        open(my $done, '>', "$control.replaced") or die;
        print $done "drawn\n";
        close $done;
    }
    if ($mode eq 'frame' && -e "$control.drain") {
        # Drain all bytes already queued by completed tmux sends before the
        # acknowledgement. Unbuffered syswrite makes the receipt observable.
        my $pending = '';
        vec($pending, fileno(STDIN), 1) = 1;
        while (select($pending, undef, undef, 0) > 0) {
            my $chunk;
            last unless sysread(STDIN, $chunk, 4096);
            record_wire($chunk);
            vec($pending, fileno(STDIN), 1) = 1;
        }
        unlink("$control.drain") or die;
        draw('');
        system('tmux', 'wait-for', '-S', "$control.ack");
    }
    if ($marker_secs > 0 && time() - $started >= $marker_secs) {
        $marker_secs = 0;
        draw($buf);
    }
    if ($mode eq 'compact' && open(my $said, '<', $control)) {
        my $row = <$said> // '';
        close($said);
        exit 0 if $row eq 'exit';
        if ($row ne '' && $row ne $above) { $above = $row; draw($buf); }
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, $ch, 1);
    if ($mode =~ /^stall(\d+)$/ && !$stalled) {
        # A busy event loop (a compacting claude): the first byte of input finds
        # the TUI mid-work, so it reads and draws nothing for N ms, then catches
        # up on everything the pty queued meanwhile, in order.
        $stalled = 1;
        select(undef, undef, undef, $1 / 1000);
    }
    record_wire($ch);
    # Only a dictation case arms onwarm. The fake advances on actual input,
    # so a screen observed by ae cannot stand in for a Space on the pane wire.
    if ($mode eq 'frame' && !$pasting && $ch eq ' ' && ($voice_spaces || -e "$control.onwarm")) {
        ++$voice_spaces;
        next if $voice_spaces == 2 && transition_frame('onwarm');
        next if $voice_spaces == 5 && transition_frame('onhold');
        next if $voice_spaces == 6 && transition_frame('onrepeat');
    }
    transition_frame('onescape') if !$pasting && $ch eq "\e";
    if (!$pasting && $ch eq "\x15") {   # C-u clears the line, and is counted
        open(my $cu, '>>', "$enters.cu") or die;
        print $cu "cu\n";
        close($cu);
        $buf = '';
        draw($buf);
        next;
    }
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; next; }
    if ($buf =~ s/\e\[201~\z//) {
        $pasting = 0;
        next if $busy_spec && transition_frame('onpaste', $buf);
        transition_frame('onpaste');
        exit 0 if $mode eq 'vanish';
        $buf .= ' HUMAN-DRAFT' if $mode eq 'humanafter' && !$human_done++;   # a human typed beside the FIRST paste
        if ($mode eq 'wsedit' && !$human_done++) { $buf =~ s/ LONG BODY/  LONG BODY/; }   # a human widened one space inside the pointer
        if ($mode eq 'partial' && !$human_done++) { $buf = substr($buf, 0, 120); }   # a human cut the pointer short
        draw($buf) if $marker_secs == 0;
        next;
    }
    if ($pasting && $ch eq "\r") {
        # tmux `paste-buffer` (no -r) replaces LF with CR on the wire, so a
        # receiver that keeps the bytes it was given maps it back inside a
        # bracketed paste — which is what makes the payload byte-exact.
        chop($buf);
        $buf .= "\n";
        next;
    }
    if (!$pasting && ($ch eq "\r" || $ch eq "\n")) {
        open(my $keys, '>>', $enters) or die;
        print $keys "enter\n";
        close($keys);
        # The Enter itself is already IN the buffer: strip it before any
        # question is asked of what the composer holds.
        $buf =~ s/[\r\n]\z//;
        next if transition_frame('onenter', $buf);
        if ($mode eq 'staged' && $buf eq "[Pasted Content 42 chars]") {
            # The harness drains a staged chip on Enter: the box clears, and
            # the earlier paste is not this turn's receipt.
            $buf = "";
            draw("") if $marker_secs == 0;
            next;
        }
        if ($mode eq 'staged-stuck' && $buf eq "[Pasted Content 42 chars]") {
            # "turn-submit backlog full": the chip stays exactly where it was.
            draw($buf) if $marker_secs == 0;
            next;
        }
        if ($mode eq 'swallow') {
            draw($buf) if $marker_secs == 0;
            next;
        }
        open(my $fh, '>>', $out) or die;
        binmode($fh);
        print $fh $buf;
        close($fh);
        $buf = "";
        $mode eq 'queued' ? draw_queued() : draw("") if $marker_secs == 0;
        next;
    }
    # Hold delimiter prefixes too: drawing ESC[200 before the final '~'
    # emits an unfinished terminal escape and corrupts the idle frame.
    my $paste_prefix = $buf =~ /\e(?:\[|\[2|\[20|\[200)?\z/;
    # Publish a bracketed paste after its terminator and the mode's edits.
    # Per-byte redraws expose an exact pointer just before partial/wsedit
    # changes it, so a sender can prove that transient pre-edit frame.
    draw($buf) if $marker_secs == 0 && !$pasting && !$paste_prefix;
}
"#;

/// Wait until the [`FAKE_TUI`] now running in `pane` has drawn, by its own
/// receipt: `control.drawn` holds the pid of each start that drew. A pid is one
/// start's, so a frame an earlier start left on the screen proves nothing, and
/// `pane_pid` is the fake's own because every caller's command ends in `exec`.
pub(crate) fn wait_fake_drawn(
    tmux: impl Fn(&[&str]) -> (bool, String),
    pane: &str,
    control: &Path,
) {
    let receipt = control.with_extension("drawn");
    observe(
        tmux,
        &["display-message", "-p", "-t", pane, "#{pane_pid}"],
        Instant::now() + PANE_WAIT,
        |pid| {
            std::fs::read_to_string(&receipt)
                .is_ok_and(|drawn| drawn.lines().any(|line| line == pid.trim()))
        },
    );
}

/// One isolated server, one stamped pane running [`FAKE_TUI`], and a session
/// directory whose meta names the tool.
///
/// Shared with `super::brief_retry`, which needs the one thing only a real
/// pane can answer: what a tool actually RECEIVED. A scripted helper can prove
/// that a delivery was attempted; only this can prove the bytes.
pub(crate) struct Rig {
    scratch: PathBuf,
    sock: PathBuf,
    pub(crate) dir: PathBuf,
    session: String,
    pub(crate) pane: String,
    received: PathBuf,
    enters: PathBuf,
}

impl Rig {
    pub(crate) fn new(tag: &str, tool: &str, marker_secs: u32) -> Self {
        Self::with_mode(tag, tool, marker_secs, "")
    }

    fn with_mode(tag: &str, tool: &str, marker_secs: u32, mode: &str) -> Self {
        Self::with_mode_frame(tag, tool, marker_secs, mode, None)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Keeps fixture setup in launch order."
    )]
    fn with_mode_frame(
        tag: &str,
        tool: &str,
        marker_secs: u32,
        mode: &str,
        frame: Option<&str>,
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let scratch = super::cli::OwnedScratch::root("dlv", tag).keep();
        let script = scratch.join("faketui.pl");
        assert!(std::fs::write(&script, FAKE_TUI).is_ok(), "the fake TUI");
        assert!(
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).is_ok(),
            "an executable fake TUI"
        );
        let session = format!("dl{tag}");
        let received = scratch.join("received");
        let enters = scratch.join("enters");
        assert!(std::fs::write(&received, "").is_ok(), "the receipt file");
        assert!(
            std::fs::write(&enters, "").is_ok(),
            "the Enter receipt file"
        );
        let rig = Self {
            scratch: scratch.clone(),
            sock: scratch.join("sock"),
            dir: scratch.join("sessions").join(&session),
            session: session.clone(),
            pane: String::new(),
            received,
            enters,
        };
        if let Some(frame) = frame {
            assert!(
                std::fs::write(scratch.join("control"), frame).is_ok(),
                "setup: initial frame"
            );
            assert!(
                std::fs::write(rig.received.with_extension("wire"), "").is_ok(),
                "setup: wire file"
            );
        }
        let interpreter = if mode == "codex-busy-spec" {
            let target = scratch.join("codex");
            assert!(
                std::fs::copy("/usr/bin/perl", &target).is_ok(),
                "a process named codex"
            );
            crate::warm::perl(&target);
            target.display().to_string()
        } else {
            "perl".to_owned()
        };
        let command = format!(
            "exec {interpreter} {} {} {} 400 {tool} {marker_secs} {mode} {}",
            script.display(),
            rig.received.display(),
            rig.enters.display(),
            scratch.join("control").display(),
        );
        assert!(
            rig.tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-x",
                if mode == "codex-busy-spec" {
                    "720"
                } else {
                    "400"
                },
                "-y",
                "40",
                "-s",
                &session,
                &command,
            ])
            .0,
            "the fake TUI pane starts"
        );
        let pane = first_pane(
            |args| rig.tmux(args),
            &["-s", "-t", &session],
            Instant::now() + SETUP_WAIT,
        );
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", "main"])
                .0
        );
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "tui"])
                .0
        );
        assert!(std::fs::create_dir_all(&rig.dir).is_ok(), "a session dir");
        assert!(
            std::fs::write(
                rig.dir.join("meta"),
                format!(
                    "session={session}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=tui\nagent_bin.main={tool}\nlaunch_id.main=tok-rig\n",
                    rig.sock.display()
                ),
            )
            .is_ok(),
            "a meta file"
        );
        let mut rig = rig;
        rig.pane = pane;
        if frame.is_some() {
            let ready = scratch.join("control.ready");
            assert!(rig.tmux(&["wait-for", &ready.to_string_lossy()]).0);
        }
        rig.settle();
        rig
    }

    fn server(&self) -> ServerId {
        ServerId::Selected(Selector::Socket(self.sock.clone()))
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let output = self.tmux_output(tail);
        (output.succeeded, output.stdout)
    }

    /// [`Self::tmux`], keeping the status and stderr of a refusal.
    fn tmux_output(&self, tail: &[&str]) -> TmuxOutput {
        let mut args = ae::tmux::server_args(&self.server());
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        capture_tmux(&args, &self.scratch)
    }

    /// Wait until the pane really runs a shell. `respawn-pane` returns before
    /// its child has exec'd, so the pane can still read `tmux`, and a delivery
    /// sees a live pane with a blank composer rather than a dead one. Only
    /// `pane_current_command` is read, never the frame the refusal is decided
    /// on.
    fn wait_for_shell(&self) {
        pane_command(
            |args| self.tmux(args),
            &self.pane,
            Instant::now() + PANE_WAIT,
            is_shell,
        );
    }

    /// Wait until the pane has drawn something — perl's start-up, not the
    /// product's.
    fn settle(&self) {
        let drawn = await_evidence(WITNESS_WAIT, || {
            let (ok, screen) = self.tmux(&["capture-pane", "-p", "-t", &self.pane]);
            (ok && !screen.trim().is_empty()).then_some(())
        });
        assert!(
            drawn.is_some(),
            "the fake TUI never drew anything within {WITNESS_WAIT:?}"
        );
    }

    /// Poll, under [`WITNESS_WAIT`], until the PRODUCTION sensor reads the
    /// composer occupied: the draft the test typed is in the box.
    fn composer_reads_occupied(&self) -> bool {
        await_evidence(WITNESS_WAIT, || {
            deliver::input_busy(&self.server(), &self.pane, InputModel::BorderDelimited)
                .then_some(())
        })
        .is_some()
    }

    /// The median wall time of five reads of the production sensor on an
    /// unchanged pane: this host's cost of ONE quiet-gate snapshot right now.
    fn snapshot_cost(&self) -> Duration {
        let mut costs: Vec<Duration> = (0..5)
            .map(|_| {
                let started = Instant::now();
                let _ =
                    deliver::input_busy(&self.server(), &self.pane, InputModel::BorderDelimited);
                started.elapsed()
            })
            .collect();
        costs.sort();
        costs.get(2).copied().unwrap_or_default()
    }

    /// Run one core subcommand from this pane.
    pub(crate) fn run(
        &self,
        sub: &str,
        tail: &[&str],
        envs: &[(&str, &str)],
    ) -> (Option<i32>, String) {
        let (code, _, stderr) = self.run_said(sub, tail, envs);
        (code, stderr)
    }

    /// [`Rig::run`] with stdout: the exit code, stdout and stderr.
    fn run_said(
        &self,
        sub: &str,
        tail: &[&str],
        envs: &[(&str, &str)],
    ) -> (Option<i32>, String, String) {
        let mut command = ae();
        command
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", &self.pane)
            .env_remove("AE_SENDER_OVERRIDE")
            .arg(sub)
            .arg(&self.dir)
            .args(tail);
        for (key, value) in envs {
            command.env(key, value);
        }
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Everything the TUI has SUBMITTED, waiting briefly for it.
    pub(crate) fn submitted(&self) -> String {
        for _ in 0..120 {
            let seen = std::fs::read_to_string(&self.received).unwrap_or_default();
            if !seen.is_empty() {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        std::fs::read_to_string(&self.received).unwrap_or_default()
    }

    pub(super) fn enter_count(&self) -> usize {
        std::fs::read_to_string(&self.enters)
            .unwrap_or_default()
            .lines()
            .count()
    }

    pub(crate) fn events(&self) -> String {
        std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }

    /// A claude seat `ae compact` admits: the Claude-shaped fake, the meta's
    /// session id, the session's UUID option and a launch stamp to hold.
    fn compact(tag: &str) -> Self {
        let rig = Self::with_mode(tag, "claude", 0, "compact");
        let set = [
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            COMPACT_UUID,
        ];
        assert!(rig.tmux(&set).0, "setup: the session UUID option");
        let read = ["show-options", "-v", "-t", &rig.session, "@ae_session_uuid"];
        assert_eq!(rig.tmux(&read).1.trim(), COMPACT_UUID, "setup: A1 option");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).unwrap_or_default();
        let meta = format!("{meta}session_id={COMPACT_UUID}\n");
        assert!(
            std::fs::write(rig.dir.join("meta"), &meta).is_ok(),
            "setup: the incarnation rows"
        );
        for key in [
            "session_id=",
            "seat.main=",
            "agent_bin.main=",
            "launch_id.main=",
        ] {
            assert_eq!(meta.matches(key).count(), 1, "setup: A1 {key} once");
        }
        rig.restamp("1789000000");
        rig.await_frame("fake tui transcript");
        assert!(
            !deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited),
            "setup: A2 an empty composer"
        );
        rig
    }

    /// Poll, bounded, until the PRODUCTION grammar judges the fake's frame by
    /// `row`: a frame it cannot read fails here, as setup, never as behaviour.
    fn await_frame(&self, row: &str) -> ae::harness_state::FrameReading {
        await_evidence(RUN_WAIT, || {
            ae::transport::capture_pane(&self.server(), &self.pane)
                .and_then(|capture| {
                    ae::harness_state::read_frame(&capture, ae::tool::ToolKind::Claude)
                })
                .filter(|frame| frame.current.as_deref() == Some(row))
        })
        .unwrap_or_else(|| panic!("setup: no frame judged by {row} within {RUN_WAIT:?}"))
    }

    /// Take the launch stamp away, as a seat recorded before stamps existed.
    fn unstamp(&self) {
        let stamp = self.dir.join(ae::store::LAUNCH_ATTEMPT);
        assert!(std::fs::remove_file(stamp).is_ok(), "setup: no stamp");
    }

    /// Write the launch stamp as a launch does: a new node renamed over it.
    fn restamp(&self, epoch: &str) {
        let temp = self.dir.join("stamp.tmp");
        assert!(std::fs::write(&temp, epoch).is_ok(), "a stamp");
        let stamp = self.dir.join(ae::store::LAUNCH_ATTEMPT);
        assert!(
            std::fs::rename(&temp, stamp).is_ok(),
            "the stamp renamed in"
        );
    }

    /// Tell the fake which row to draw above its box (`exit` ends it).
    fn control(&self, row: &str) {
        let temp = self.scratch.join("control.tmp");
        assert!(std::fs::write(&temp, row).is_ok(), "a control row");
        assert!(std::fs::rename(&temp, self.scratch.join("control")).is_ok());
    }

    /// `ae compact` from an external shell, the way a human runs it.
    fn compact_run(&self) -> super::cli::OwnedChild {
        let mut command = ae();
        command.env_remove("TMUX").env_remove("TMUX_PANE");
        self.compact_with(command)
    }

    /// `ae compact` from the seat's own pane, the way its harness runs it.
    fn compact_inside(&self) -> super::cli::OwnedChild {
        let mut command = ae();
        command
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", &self.pane);
        self.compact_with(command)
    }

    fn compact_with(&self, mut command: super::cli::Runner) -> super::cli::OwnedChild {
        command
            .env("AE_HOME", &self.scratch)
            .env("AE_NO_AUTOSTART", "1")
            .args(["compact", &self.session])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|why| panic!("ae compact should start: {why}"))
    }

    /// The first ledger line carrying `needle`, from the run `child` drives: no
    /// sleep ever picks a mode. The run's exit before the line is the failure,
    /// because no line can come any more, and its output is the evidence. The
    /// bound [`RUN_WAIT`] is an `Instant`, so a slow host stretches no count.
    fn await_event(&self, child: &mut super::cli::OwnedChild, needle: &str) -> String {
        use std::io::Read as _;
        let find = || {
            self.events()
                .lines()
                .find(|line| line.contains(needle))
                .map(str::to_owned)
        };
        let until = Instant::now() + RUN_WAIT;
        loop {
            if let Some(line) = find() {
                return line;
            }
            if let Ok(Some(status)) = child.try_wait() {
                // The record is written before the run exits: one more read.
                if let Some(line) = find() {
                    return line;
                }
                let (mut out, mut err) = (String::new(), String::new());
                if let Some(mut pipe) = child.stdout.take() {
                    let _ = pipe.read_to_string(&mut out);
                }
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut err);
                }
                panic!(
                    "setup: ae compact exited ({status}) before an event with {needle}: ledger {} stdout {out:?} stderr {err:?}",
                    self.events()
                );
            }
            assert!(
                Instant::now() < until,
                "setup: no event with {needle} within {RUN_WAIT:?}: {}",
                self.events()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The seat's half of the checkpoint, from this pane so both records carry
    /// its caller triple: a memo naming the ref, then the reply.
    fn answer(&self, ask: &str) {
        let reference = ask
            .split("\"ref\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_default();
        let memo = format!("{reference} re-read the brief");
        for args in [
            ["memo", "add", "--topic", "checkpoint", memo.as_str()].as_slice(),
            ["reply", reference, "saved"].as_slice(),
        ] {
            let out = ae()
                .env("AE_HOME", &self.scratch)
                .env("TMUX", format!("{},0,0", self.sock.display()))
                .env("TMUX_PANE", &self.pane)
                .arg(format!("@{}", self.session))
                .args(args)
                .output()
                .unwrap_or_else(|why| panic!("the helper should run: {why}"));
            assert!(
                out.status.success(),
                "setup: A3 {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

const COMPACT_UUID: &str = "33333333-3333-3333-3333-333333333333";
const COMPACTED: &str = "⎿  Compacted (ctrl+o to see full summary)";

/// Drive `ae compact` to its dispatch, gated on events, never on time: the
/// checkpoint answered, the `seat-compact` record written, the command
/// received exactly once.
fn dispatched(rig: &Rig) -> super::cli::OwnedChild {
    let mut child = rig.compact_run();
    let ask = rig.await_event(&mut child, "\"action\":\"ask\"");
    rig.answer(&ask);
    let record = rig.await_event(&mut child, "\"action\":\"seat-compact\"");
    assert!(
        record.contains("\"summary\":\"dispatched main\""),
        "setup: A4 {record}"
    );
    assert!(!record.contains("unverifiable"), "setup: A4 {record}");
    assert_eq!(
        rig.submitted().matches("/compact checkpoint ").count(),
        1,
        "setup: A4 one receipt"
    );
    child
}

/// The run's exit code and report.
fn finished(child: super::cli::OwnedChild) -> (Option<i32>, String) {
    let out = super::cli::bounded(child, RUN_WAIT)
        .unwrap_or_else(|| panic!("ae compact returned within {RUN_WAIT:?}"));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code(), stdout)
}

/// Where `HOLD_FLAGS` spells no pair no stamp can be held (#188).
#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
))]
fn no_hold_ends(_: &str, _: Option<i32>) -> bool {
    false
}
#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
)))]
fn no_hold_ends(stdout: &str, code: Option<i32>) -> bool {
    let end = "dispatched (unobserved: guard unavailable) main (";
    assert!(stdout.starts_with(end), "{stdout}");
    assert_eq!(code, Some(1), "no hold, so no observation: {stdout}");
    true
}

#[test]
fn a_seat_read_idle_twice_on_a_new_row_after_its_dispatch_is_observed_idle() {
    let rig = Rig::compact("cidle");
    let child = dispatched(&rig);
    rig.control(COMPACTED);
    let (code, stdout) = finished(child);
    if no_hold_ends(&stdout, code) {
        return;
    }
    assert!(
        stdout.starts_with("dispatched (observed idle) main ("),
        "{stdout}"
    );
    assert!(
        !stdout.contains("compacted"),
        "never a compaction claim: {stdout}"
    );
    assert_eq!(code, Some(0), "every admitted seat observed idle: {stdout}");
    let events = rig.events();
    let dispatch = events.find("\"action\":\"seat-compact\"");
    let observed = events.find("\"summary\":\"observed idle main\"");
    assert!(dispatch.is_some() && observed > dispatch, "{events}");
}

#[test]
fn a_seat_gone_after_its_dispatch_is_unobserved_and_fails_the_run() {
    let rig = Rig::compact("cexit");
    let child = dispatched(&rig);
    rig.control("exit");
    let (code, stdout) = finished(child);
    assert!(stdout.starts_with("dispatched (unobserved: "), "{stdout}");
    assert!(rig.events().contains("\"summary\":\"unobserved main\""));
    assert_eq!(
        code,
        Some(1),
        "an admitted seat not observed idle: {stdout}"
    );
}

#[test]
fn a_launch_stamp_rewritten_after_the_dispatch_reads_as_relaunched() {
    let rig = Rig::compact("cstamp");
    let child = dispatched(&rig);
    rig.restamp("1789000001");
    rig.control(COMPACTED);
    let (code, stdout) = finished(child);
    if no_hold_ends(&stdout, code) {
        return;
    }
    assert!(
        stdout.starts_with("dispatched (unobserved: relaunched) main ("),
        "{stdout}"
    );
    assert_eq!(code, Some(1), "{stdout}");
}

#[test]
fn a_launch_stamp_removed_after_the_dispatch_reads_as_relaunched() {
    let rig = Rig::compact("cunlink");
    let child = dispatched(&rig);
    rig.unstamp();
    rig.control(COMPACTED);
    let (code, stdout) = finished(child);
    if no_hold_ends(&stdout, code) {
        return;
    }
    assert!(
        stdout.starts_with("dispatched (unobserved: relaunched) main ("),
        "{stdout}"
    );
    assert_eq!(code, Some(1), "{stdout}");
}

#[test]
fn a_seat_with_no_launch_stamp_is_still_dispatched_and_reads_guard_unavailable() {
    let rig = Rig::compact("cnostamp");
    rig.unstamp();
    let child = dispatched(&rig);
    let (code, stdout) = finished(child);
    assert!(
        stdout.starts_with("dispatched (unobserved: guard unavailable) main ("),
        "{stdout}"
    );
    assert_eq!(code, Some(1), "{stdout}");
}

#[test]
fn a_seat_running_compact_itself_is_skipped_before_its_checkpoint_and_fails_the_run() {
    let rig = Rig::compact("cinit");
    let (code, stdout) = finished(rig.compact_inside());
    let line = stdout.lines().next().unwrap_or_default();
    assert!(
        line.starts_with("skipped (initiating seat) main ("),
        "{stdout}"
    );
    assert!(line.ends_with("from a shell outside every seat to compact it"));
    assert!(!rig.events().contains("\"action\":\"ask\""), "no ask");
    assert!(!rig.submitted().contains("/compact"), "nothing pasted");
    assert_eq!(code, Some(1), "admitted, never observed idle: {stdout}");
}

#[test]
fn the_compact_fake_reaches_the_production_dispatch_on_a_recognised_frame() {
    let rig = Rig::compact("csetup");
    let child = dispatched(&rig);
    rig.control(COMPACTED);
    let frame = rig.await_frame(COMPACTED);
    assert_eq!(
        frame.state,
        ae::harness_state::HarnessState::Idle,
        "setup: A5"
    );
    assert!(finished(child).0.is_some(), "setup: the run returned");
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

/// A caller pane on a DIFFERENT server from [`Rig`]'s target. Its helper
/// directory shares the target's sessions root, so cross-session resolution
/// must read the target meta and switch servers rather than using ambient.
struct RelayCaller {
    scratch: PathBuf,
    sock: PathBuf,
    dir: PathBuf,
    session: String,
    pane: String,
}

impl RelayCaller {
    fn new(target: &Rig, tag: &str, meta_agent: bool) -> Self {
        let scratch = target.scratch.join(format!("caller-{tag}"));
        assert!(std::fs::create_dir_all(&scratch).is_ok());
        let sock = scratch.join("sock");
        let session = format!("orch{tag}");
        let server = ServerId::Selected(Selector::Socket(sock.clone()));
        let mut args = ae::tmux::server_args(&server);
        args.extend(
            [
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                &session,
                "tail -f /dev/null",
            ]
            .map(ToOwned::to_owned),
        );
        assert!(run_tmux(&args, &scratch).0, "the relay caller starts");
        let mut args = ae::tmux::server_args(&server);
        args.extend(
            ["list-panes", "-s", "-t", &session, "-F", "#{pane_id}"].map(ToOwned::to_owned),
        );
        let pane = run_tmux(&args, &scratch)
            .1
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        assert!(!pane.is_empty());
        for (key, value) in [("@ae_slot", "main"), ("@ae_agent", "orchestrator")] {
            let mut args = ae::tmux::server_args(&server);
            args.extend(["set-option", "-p", "-t", &pane, key, value].map(ToOwned::to_owned));
            assert!(run_tmux(&args, &scratch).0);
        }
        let dir = target.scratch.join("sessions").join(&session);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let marker = if meta_agent { "meta_agent=true\n" } else { "" };
        assert!(
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session={session}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=orchestrator\nagent_bin.main=codex\n{marker}",
                    sock.display()
                ),
            )
            .is_ok()
        );
        Self {
            scratch,
            sock,
            dir,
            session,
            pane,
        }
    }

    fn server(&self) -> ServerId {
        ServerId::Selected(Selector::Socket(self.sock.clone()))
    }

    fn run(&self, target: &str, text: &str) -> (Option<i32>, String) {
        self.run_from(&self.dir, target, text)
    }

    fn run_from(&self, helper_dir: &Path, target: &str, text: &str) -> (Option<i32>, String) {
        let out = ae()
            .env("TMUX", format!("{},0,0", self.sock.display()))
            .env("TMUX_PANE", &self.pane)
            .arg(ae::cli::RELAY)
            .arg(helper_dir)
            .args([
                target,
                "--quote",
                text,
                "--task",
                "Carry out the owner's request.",
            ])
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn rename_session(&self, name: &str) {
        let mut args = ae::tmux::server_args(&self.server());
        args.extend(["rename-session", "-t"].map(ToOwned::to_owned));
        args.push(format!("={}", self.session));
        args.push(name.to_owned());
        assert!(
            run_tmux(&args, &self.scratch).0,
            "the caller session renames"
        );
    }

    fn events(&self) -> String {
        std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }
}

impl Drop for RelayCaller {
    fn drop(&mut self) {
        let mut args = ae::tmux::server_args(&self.server());
        args.push("kill-server".to_owned());
        let _ = run_tmux(&args, &self.scratch);
    }
}

#[test]
fn relay_authenticates_the_actual_caller_server_not_the_invoked_helper_server() {
    let target = Rig::new("relayserver", "claude", 0);
    let privileged = RelayCaller::new(&target, "seatserver", true);
    let ordinary = RelayCaller::new(&target, "otherserver", false);
    let named = format!("{}:tui", target.session);
    let body = "do not inherit another server's authority";

    let (code, stderr) = ordinary.run_from(&privileged.dir, &named, body);

    assert_eq!(code, Some(1));
    assert_eq!(
        stderr,
        "ae: relay REFUSED — caller: caller session is not an orchestrator. Nothing was sent.\n"
    );
    assert!(target.submitted().is_empty());
    assert!(target.events().is_empty());
    assert!(ordinary.events().contains(body));
    assert!(privileged.events().is_empty());
}

#[test]
fn relay_refuses_a_foreign_caller_that_renamed_into_the_privileged_session_name() {
    let target = Rig::new("relaynamesake", "claude", 0);
    let privileged = RelayCaller::new(&target, "namesake-a", true);
    let ordinary = RelayCaller::new(&target, "namesake-b", false);
    ordinary.rename_session(&privileged.session);
    let named = format!("{}:tui", target.session);
    let body = "foreign caller must not inherit namesake authority";

    let (code, stderr) = ordinary.run_from(&privileged.dir, &named, body);

    assert_eq!(code, Some(1), "a namesake caller must be refused: {stderr}");
    assert_eq!(
        stderr,
        "ae: relay REFUSED — caller: caller session is not the recorded server. Nothing was sent.\n"
    );
    assert!(target.submitted().is_empty());
    assert!(target.events().is_empty());
    assert!(ordinary.events().is_empty());
    assert!(privileged.events().is_empty());
}

#[test]
fn a_non_orchestrator_relay_is_refused_audited_at_the_caller_and_invisible_to_the_target() {
    let target = Rig::new("relaydeny", "claude", 0);
    let caller = RelayCaller::new(&target, "denied", false);
    let named = format!("{}:tui", target.session);
    let body = "pretend this is human";
    let (code, stderr) = caller.run(&named, body);
    assert_eq!(code, Some(1));
    assert_eq!(
        stderr,
        "ae: relay REFUSED — caller: caller session is not an orchestrator. Nothing was sent.\n"
    );
    assert!(target.submitted().is_empty());
    assert!(target.events().is_empty());
    let events = caller.events();
    assert!(events.contains("\"action\":\"relay\""), "{events}");
    assert!(
        events.contains(&format!("\"target\":\"{named}\"")),
        "{events}"
    );
    assert!(
        events.contains(body),
        "the refused full text is audited: {events}"
    );
    assert!(!events.contains("⟦ae:msg from"), "{events}");
}

/// A MULTI-LINE body reaches a modelled TUI byte for byte, and the recovery
/// record holds the same bytes.
#[test]
fn a_multi_line_body_reaches_a_modelled_tui_byte_for_byte() {
    let rig = Rig::new("exact", "claude", 0);
    let body = "first line\nsecond\tline with  spaces\nthird ⟦unicode⟧ line";
    let (code, stdout, stderr) = rig.run_said(ae::cli::SEND, &["tui", body], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert_eq!(
        stdout,
        format!("send to tui (pane {}): outcome: sent\n", rig.pane),
        "a proved submit says sent"
    );
    let expected = format!("⟦ae:msg from tui⟧\n{body}");
    assert_eq!(
        rig.submitted(),
        expected,
        "the TUI received the framed body byte for byte, newlines and all"
    );
    let events = rig.events();
    let body_file = events
        .split("\"body_file\":\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap_or_default();
    assert!(
        !body_file.is_empty(),
        "the event points at a record: {events}"
    );
    assert_eq!(
        std::fs::read_to_string(body_file).unwrap_or_default(),
        expected,
        "the recovery record is the same bytes the pane got"
    );
}

/// An unmodelled TUI can swallow Enter. ae must not call that a verified
/// delivery, but it also must not turn every unmodelled helper send into a
/// failure: the paste and one Enter are a successful, explicit caveat.
#[test]
fn an_unmodelled_unsent_message_is_reported_as_unverifiable_not_delivered() {
    let rig = Rig::with_mode("unmodelled-unsent", "gemini", 0, "swallow");
    let (code, stdout, stderr) = rig.run_said(ae::cli::SEND, &["tui", "did not submit"], &[]);

    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert_eq!(
        stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane)
    );
    assert!(rig.submitted().is_empty(), "the fake TUI swallowed Enter");
    assert_eq!(rig.enter_count(), 1, "unknown never receives retry Enters");
    assert!(
        rig.events()
            .contains("\"unverifiable\":\"unmodelled-input\""),
        "the success caveat is durable: {}",
        rig.events()
    );
}

/// A reply whose submit ae proves says so, in the words a `send` uses.
#[test]
fn a_reply_whose_submit_is_proved_says_sent_on_stdout() {
    let rig = Rig::new("reply-sent", "claude", 0);
    rig.seed_human_request();
    let (code, stdout, stderr) = rig.run_said(ae::cli::REPLY, &[HUMAN_REQUEST, "the answer"], &[]);

    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert_eq!(
        stdout,
        format!("reply to tui (pane {}): outcome: sent\n", rig.pane)
    );
}

/// A box that keeps the paste leaves a reply's submit unconfirmed: it is
/// recorded, exits 0 and its one stdout line says so.
#[test]
fn a_reply_whose_submit_stays_unconfirmed_says_uncertain_on_stdout() {
    let rig = Rig::with_mode("reply-staged", "claude", 0, "swallow");
    rig.seed_human_request();
    let (code, stdout, stderr) =
        rig.run_said(ae::cli::REPLY, &[HUMAN_REQUEST, "stays in the box"], &[]);

    assert_eq!(code, Some(0), "{stderr}");
    assert!(stderr.contains("recorded as pending"), "{stderr}");
    assert_eq!(
        stdout,
        format!("reply to tui (pane {}): outcome: uncertain\n", rig.pane)
    );
}

/// A box that keeps the paste leaves the submit unconfirmed: the send records
/// it, exits 0 and its one stdout line says so.
#[test]
fn a_send_whose_submit_stays_unconfirmed_says_uncertain_on_stdout() {
    let rig = Rig::with_mode("staged-receipt", "claude", 0, "swallow");
    let (code, stdout, stderr) = rig.run_said(ae::cli::SEND, &["tui", "stays in the box"], &[]);

    assert_eq!(code, Some(0), "{stderr}");
    assert!(stderr.contains("recorded as unconfirmed"), "{stderr}");
    assert_eq!(
        stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane)
    );
}

/// Claude replaces the prompt with this queue affordance after accepting a
/// message mid-turn. It is submitted, not an occupied draft, so a verifier
/// must not inject retries into the busy pane.
#[test]
fn a_queued_claude_submission_is_confirmed_without_extra_enters() {
    let rig = Rig::with_mode("queued", "claude", 0, "queued");
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "already queued"], &[]);

    assert_eq!(
        rig.submitted(),
        "⟦ae:msg from tui⟧\nalready queued",
        "the first Enter queued the message"
    );
    assert_eq!(
        rig.enter_count(),
        1,
        "the queued affordance is submitted, never a retry target"
    );
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
}

/// FROZEN SPEC (deliver-queued, nav): a composer whose WHOLE content is
/// claude's queued-messages affordance is NOT a human draft, so a delivery
/// onto that frame proceeds — claude queues the new message behind the
/// running turn, and submit verification already reads the queued box as
/// submitted. RED pre-fix: the pre-paste occupancy read counts the 27
/// affordance cells as a draft and the second send abandons.
#[test]
fn a_send_onto_a_claude_queued_affordance_delivers_instead_of_abandoning() {
    let rig = Rig::with_mode("queued-deliver", "claude", 0, "queued");
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "first into the queue"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    // The submit verification above already observed the queued frame, so it
    // is drawn and stable: the sensor must read it NOT busy.
    assert!(
        !deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited),
        "a bare queued affordance reads IDLE"
    );
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "second behind it"],
        &[("AE_SEND_DEFER_SEC", "2")],
    );
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    let submitted = rig.submitted();
    assert!(
        submitted.contains("first into the queue") && submitted.contains("second behind it"),
        "both messages crossed the pane: {submitted:?}"
    );
    assert_eq!(
        rig.enter_count(),
        2,
        "one Enter per send — never a retry into the busy pane"
    );
}

/// A real 2.1.330 frame as ae's own seats draw it: their statusline row sits
/// between the box and the footer, and the watchdog's frame grammar needs it.
fn seat_frame(frame: &str) -> String {
    let mut rows: Vec<&str> = frame.lines().collect();
    let footer = rows.iter().rposition(|row| row.contains("⏵⏵"));
    assert!(footer.is_some(), "setup: the footer row");
    rows.insert(
        footer.unwrap_or_default(),
        "  🧠 Opus 5.5 (xhigh)  📁 seat  ctx 5%",
    );
    rows.join("\n")
}

/// What the watchdog's idle accounting reads: the PLAIN capture of the pane.
fn plain_has_human_draft(rig: &Rig) -> bool {
    let (ok, plain) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(ok, "setup: the plain capture");
    ae::harness_state::has_human_draft(&plain, ae::tool::ToolKind::Claude)
}

/// The REAL claude 2.1.330 composers after a failed turn (a Mac sleep, an
/// overload, a login, an oversized request): the box is EMPTY and the input
/// row carries claude's own hint, a cursor cell then a dim run. RED pre-fix:
/// the send counted the 27 hint cells as a draft and abandoned, so a seat that
/// slept stayed stalled until a human typed.
#[test]
fn a_send_onto_a_claude_error_hint_composer_delivers_instead_of_abandoning() {
    for (tag, frame) in [
        (
            "resend",
            include_str!("../fixtures/claude-composer/claude-resend-try-again-2.1.330.esc"),
        ),
        (
            "oncefixed",
            include_str!("../fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc"),
        ),
        (
            "rewind",
            include_str!("../fixtures/claude-composer/claude-rewind-hint-2.1.330.esc"),
        ),
    ] {
        let rig = Rig::with_frame(&format!("hint-{tag}"), "claude", &seat_frame(frame));
        // The watchdog reads this frame as an empty box, so its nudge may try.
        assert!(
            !plain_has_human_draft(&rig),
            "{tag}: no draft in accounting"
        );
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "wake up"],
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        assert_eq!(code, Some(0), "{tag}: {stderr}");
        assert!(rig.submitted().ends_with("wake up"), "{tag}: the body");
        assert_eq!(rig.enter_count(), 1, "{tag}: one normal submit");
    }
}

/// The same words TYPED into the same box are a draft ae must never paste
/// into (real 2.1.330 captures, the cursor at the end and at the start): the
/// refusal carries the evidence line and nothing reaches the pane. GREEN on
/// both sides of the fix.
#[test]
fn the_error_hint_words_typed_into_the_box_still_abandon_the_send() {
    for (tag, frame) in [
        (
            "end",
            include_str!("../fixtures/claude-composer/claude-typed-resend-cursor-end-2.1.330.esc"),
        ),
        (
            "home",
            include_str!("../fixtures/claude-composer/claude-typed-resend-cursor-home-2.1.330.esc"),
        ),
    ] {
        let rig = Rig::with_frame(&format!("typed-{tag}"), "claude", &seat_frame(frame));
        // Half one: a PLAIN capture cannot tell these typed words from the hint
        // (the named residual), so idle accounting reads no draft.
        assert!(!plain_has_human_draft(&rig), "{tag}: plain accounting");
        // Half two, the safety: the send re-reads the STYLED box and abandons.
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "overwrite me"],
            &[("AE_SEND_DEFER_SEC", "1")],
        );
        assert_eq!(code, Some(1), "{tag}: {stderr}");
        assert_eq!(
            stderr,
            "ae: send to tui ABANDONED — target stayed busy (composer occupied: 27 content cells on 1 row); not clear within 1s (AE_SEND_DEFER_SEC overrides). Re-send.\n",
            "{tag}"
        );
        assert!(rig.wire().is_empty(), "{tag}: nothing reached the pane");
    }
}

/// FROZEN SPEC (deliver-queued, nav, D2): the affordance plus ANY other cell
/// is still a human draft and still defers, then abandons loudly with the
/// byte-identical evidence line. GREEN on both sides of the fix.
#[test]
fn a_queued_affordance_with_a_draft_beside_it_still_defers_and_abandons() {
    let rig = Rig::new("queued-draft", "claude", 0);
    assert!(
        rig.tmux(&[
            "send-keys",
            "-t",
            &rig.pane,
            "-l",
            "Press up to edit queued messages plus more"
        ])
        .0
    );
    // The sensor must SEE it before the send is asked to, as in the draft
    // test below: the polled reading is the proof.
    let seen = (0..100).any(|_| {
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(seen, "affordance plus a draft reads OCCUPIED");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "overwrite me"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    // 27 affordance cells plus "plusmore": the whole box is the evidence.
    assert_eq!(
        stderr,
        "ae: send to tui ABANDONED — target stayed busy (composer occupied: 35 content cells on 1 row); not clear within 1s (AE_SEND_DEFER_SEC overrides). Re-send.\n"
    );
    assert!(
        rig.submitted().is_empty(),
        "nothing was submitted over the draft"
    );
    let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(screen.contains("plus more"), "{screen}");
}

/// FROZEN SPEC (deliver-queued, nav, D2): the phrase in a NON-claude box is
/// still a draft — the affordance match is `BorderDelimited` only. Kills a
/// mutant that drops the model check. GREEN on both sides of the fix.
#[test]
fn the_queued_phrase_in_a_codex_box_is_still_a_draft() {
    let rig = Rig::new("queued-codex", "codex", 0);
    assert!(
        rig.tmux(&[
            "send-keys",
            "-t",
            &rig.pane,
            "-l",
            "Press up to edit queued messages"
        ])
        .0
    );
    // The sensor must SEE it before the send is asked to, as in the draft
    // test above: the polled reading is the proof.
    let seen = (0..100).any(|_| {
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::StyleDelimited) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(seen, "the phrase in a codex box reads OCCUPIED");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "overwrite me"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "ae: send to tui ABANDONED — target stayed busy (composer occupied: 27 content cells on 1 row); not clear within 1s (AE_SEND_DEFER_SEC overrides). Re-send.\n"
    );
    assert!(
        !rig.submitted().contains("overwrite me"),
        "nothing was submitted over the draft"
    );
}

/// The queue hint's words TYPED into a claude box are a draft: only the
/// measured placeholder RENDERING (a cursor cell, then a dim run) is chrome,
/// and a person's keystrokes are plain text. RED pre-fix: the text alone
/// matched, so the send pasted over the draft.
#[test]
fn the_queued_phrase_typed_into_a_claude_box_is_a_draft() {
    let rig = Rig::new("queued-typed", "claude", 0);
    assert!(
        rig.tmux(&[
            "send-keys",
            "-t",
            &rig.pane,
            "-l",
            "Press up to edit queued messages"
        ])
        .0
    );
    let seen = (0..100).any(|_| {
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(seen, "the typed phrase in a claude box reads OCCUPIED");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "overwrite me"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "ae: send to tui ABANDONED — target stayed busy (composer occupied: 27 content cells on 1 row); not clear within 1s (AE_SEND_DEFER_SEC overrides). Re-send.\n"
    );
    assert!(
        !rig.submitted().contains("overwrite me"),
        "nothing was submitted over the draft"
    );
}

/// A TUI that exits after paste leaves an unprovable seat. Refuse before
/// Enter, preserve the body and never fabricate a confirmed delivery.
#[test]
fn a_pane_that_vanishes_after_paste_is_refused_before_enter() {
    let rig = Rig::with_mode("capture-lost", "claude", 0, "vanish");
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "capture vanished"], &[]);

    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("REFUSED") && stderr.contains("no Enter was sent"),
        "{stderr}"
    );
    assert!(
        rig.submitted().is_empty(),
        "the vanished pane received no Enter"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter reached the vanished pane");
    let events = rig.events();
    assert_eq!(
        events
            .lines()
            .filter(|line| line.contains("\"action\":\"refused\""))
            .count(),
        1,
        "{events}"
    );
    assert!(
        !events.contains("\"action\":\"send\"") && !events.contains("unverifiable"),
        "{events}"
    );
    let body_file = stderr
        .split("body preserved at ")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default();
    assert_eq!(
        std::fs::read_to_string(body_file.trim_end_matches('.')).unwrap_or_default(),
        "⟦ae:msg from tui⟧\ncapture vanished"
    );
}

/// A successful unmodelled send remains a success. The caveat is informational
/// and must not reclassify the six unmodelled adapters as delivery failures.
#[test]
fn an_unmodelled_submission_lands_with_a_success_caveat_not_a_failure() {
    let rig = Rig::new("unmodelled-landed", "gemini", 0);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "landed anyway"], &[]);

    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert_eq!(rig.submitted(), "⟦ae:msg from tui⟧\nlanded anyway");
    assert!(
        rig.events()
            .contains("\"unverifiable\":\"unmodelled-input\"")
    );
}

/// A send DEFERS while the target's input box holds unsent content, and
/// abandons LOUDLY at the bound rather than clobbering it — naming which
/// half held on the operator line and in the journalled diagnostic.
#[test]
fn a_send_defers_while_the_input_box_holds_a_draft_and_abandons_loudly() {
    let rig = Rig::new("busy", "claude", 0);
    assert!(
        rig.tmux(&["send-keys", "-t", &rig.pane, "-l", "half a question"])
            .0
    );
    // The sensor must SEE it before the send is asked to. The polled reading
    // is the proof; a second read would race the pane's redraw (measured on
    // the macos-15 lane: first read OCCUPIED, immediate re-read not).
    let seen = (0..100).any(|_| {
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(seen, "a draft in the box reads OCCUPIED");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "overwrite me"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "ae: send to tui ABANDONED — target stayed busy (composer occupied: 13 content cells on 1 row); not clear within 1s (AE_SEND_DEFER_SEC overrides). Re-send.\n"
    );
    assert!(
        rig.submitted().is_empty(),
        "nothing was submitted over the draft"
    );
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\""),
        "an abandoned send journals its diagnostic: {events}"
    );
    assert!(
        events.contains("refused: target stayed busy (composer occupied); overwrite me"),
        "the journal names which half held: {events}"
    );
    // The draft is still there, untouched — which is the whole point.
    let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(screen.contains("half a question"), "{screen}");
}

/// A composer holding ONLY an ae-staged paste chip is not a human draft: the
/// send submits that chip once — never pasting a second message over it — and
/// then delivers normally.
#[test]
fn a_send_flushes_an_ae_staged_chip_once_and_then_delivers_over_it() {
    let rig = Rig::with_mode("staged-flush", "muse", 0, "staged");
    assert!(
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited),
        "the staged chip reads OCCUPIED, as it did in the field"
    );
    // The defer bounds the chip's settle wait and the clear after its Enter; a
    // send that finds the box clear returns at once, so a generous budget costs
    // nothing here and only a starved machine ever spends it.
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "after the chip"],
        &[("AE_SEND_DEFER_SEC", "30")],
    );
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert_eq!(
        rig.submitted(),
        "⟦ae:msg from tui⟧\nafter the chip",
        "the new message alone crossed the pane"
    );
    assert_eq!(
        rig.enter_count(),
        2,
        "one Enter drains the stalled chip, one submits the send — never a third"
    );
}

/// The last chip proof was true when captured. The agent leaves before the
/// quiet gate can submit the chip. This send has not pasted its own body.
#[test]
#[allow(
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "the staged-chip test keeps its private shim beside the assertions that use it"
)]
fn spawnwin_the_quiet_gate_withholds_chip_enter_after_the_agent_exits() {
    use std::os::unix::fs::PermissionsExt;

    const SHIM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(time sleep);

my ($tmux, $sock, $pane, $trace) = @ENV{qw(CHIP_TMUX CHIP_SOCKET CHIP_PANE CHIP_TRACE)};
my @words = @ARGV;
my @encoding;
push @encoding, shift @words if @words && $words[0] eq '-u';
sub capture {
    open my $fh, '-|', $tmux, @encoding, '-S', $sock, @_ or die "tmux: $!";
    local $/;
    my $out = <$fh> // '';
    close $fh or die "tmux @_ failed: $?";
    return $out;
}
sub note {
    open my $fh, '>>', $trace or die "trace: $!";
    print {$fh} "$_[0]\n";
    close $fh or die "trace: $!";
}
sub trace_has {
    open my $fh, '<', $trace or return 0;
    return scalar grep { $_ eq "$_[0]\n" } <$fh>;
}
if (@words >= 3 && $words[0] eq '-S' && $words[1] eq $sock) {
    my @args = @words[2 .. $#words];
    my ($cmd) = @args;
    my $target = grep { $args[$_] eq '-t' && $args[$_ + 1] eq $pane } 1 .. $#args - 1;
    if ($target && $cmd eq 'capture-pane' && !trace_has('shell')) {
        my $screen = capture(@args);
        if (index($screen, '[Pasted Content 42 chars]') != -1) {
            if (!grep { $_ eq '-e' } @args) {
                note('settle capture');
            } elsif (trace_has('settle capture')) {
                if (trace_has('staged verdict')) {
                    note('chip proof');
                    my $command = capture('display-message', '-p', '-t', $pane, '#{pane_current_command}');
                    die "fixture was already a shell" unless $command =~ /perl/;
                    capture('respawn-pane', '-k', '-t', $pane, '/bin/sh');
                    my $deadline = time() + 8;
                    until (capture('display-message', '-p', '-t', $pane, '#{pane_current_command}')
                           =~ /(?:^|\/)-?(?:bash|zsh|fish|sh|dash)\s*\z/) {
                        die "fixture did not witness the shell" if time() > $deadline;
                        sleep(0.025);
                    }
                    note('shell');
                } else {
                    note('staged verdict');
                }
            }
        }
        print $screen;
        exit 0;
    }
    if ($target && ($cmd eq 'paste-buffer' || ($cmd eq 'send-keys' && $args[-1] eq 'Enter'))) {
        note($cmd eq 'paste-buffer' ? 'paste attempt' : 'enter attempt');
        exit 1;
    }
}
exec {$tmux} $tmux, @ARGV;
"#;

    let rig = Rig::with_mode("swflushchip", "muse", 0, "staged");
    let inherited = std::env::var_os("PATH").expect("fixture PATH");
    let tmux = std::env::split_paths(&inherited)
        .map(|directory| directory.join("tmux"))
        .find(|candidate| candidate.is_file())
        .expect("real tmux");
    let bin = rig.scratch.join("chip-shim");
    std::fs::create_dir(&bin).expect("shim directory");
    let shim = bin.join("tmux");
    std::fs::write(&shim, SHIM).expect("tmux fault shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .expect("executable shim");
    crate::warm::script(&shim);
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
        .expect("shim PATH");
    let trace_file = rig.scratch.join("chip-trace");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "Please check the delivery receipt."],
        &[
            ("PATH", path.to_str().expect("PATH")),
            ("AE_SEND_DEFER_SEC", "5"),
            ("CHIP_TMUX", tmux.to_str().expect("tmux path")),
            ("CHIP_SOCKET", rig.sock.to_str().expect("private socket")),
            ("CHIP_PANE", &rig.pane),
            ("CHIP_TRACE", trace_file.to_str().expect("trace path")),
        ],
    );
    let trace = std::fs::read_to_string(trace_file).unwrap_or_default();
    let diagnostic = format!("trace: {trace:?}\nstderr: {stderr}");
    assert!(
        trace.contains("staged verdict\nchip proof\nshell\n"),
        "{diagnostic}"
    );
    assert!(
        trace.matches("settle capture\n").count() >= 2,
        "{diagnostic}"
    );
    assert!(!trace.contains("attempt"), "{diagnostic}");
    assert_eq!(code, Some(1), "{diagnostic}");
    let detail = stderr.to_ascii_lowercase();
    assert!(
        detail.contains("nothing pasted") || detail.contains("nothing was pasted"),
        "{diagnostic}"
    );
    assert_eq!(rig.enter_count(), 0, "{diagnostic}");
}

/// A chip the harness never drains is submitted exactly ONCE, and the send then
/// abandons loudly: the retry is bounded, not a loop, and nothing is pasted
/// over the chip.
#[test]
fn a_chip_the_harness_never_drains_is_submitted_once_and_abandons_loudly() {
    let rig = Rig::with_mode("staged-stuck", "muse", 0, "staged-stuck");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "over a refused chip"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("ABANDONED — target stayed busy"),
        "{stderr}"
    );
    assert_eq!(
        rig.enter_count(),
        1,
        "exactly one flush Enter; a second would be the unbounded retry"
    );
    assert!(
        rig.submitted().is_empty(),
        "nothing was pasted over the chip"
    );
    let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(screen.contains("[Pasted Content 42 chars]"), "{screen}");
}

/// A pane that shows text but no live prompt is UNREADABLE, never occupied:
/// the deferral fails closed and both surfaces say which.
#[test]
fn a_promptless_pane_abandons_as_unreadable_never_occupied() {
    let rig = Rig::new("unreadable", "claude", 0);
    assert!(
        rig.tmux(&[
            "respawn-pane",
            "-k",
            "-t",
            &rig.pane,
            "exec perl -e 'print \"still working...\\n\"; sleep 300'",
        ])
        .0,
        "the pane drops its prompt but keeps a process"
    );
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "hello"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr
            .contains("ABANDONED — target stayed busy (composer unreadable: no live prompt row);"),
        "{stderr}"
    );
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\""),
        "the diagnostic is journalled: {events}"
    );
    assert!(
        events.contains("refused: target stayed busy (composer unreadable); hello"),
        "the journal keeps the unreadable verdict: {events}"
    );
}

/// An attached client watching an IDLE composer holds the attention half:
/// the deferral names it, and the journal keeps the clause.
#[test]
fn a_watched_idle_composer_abandons_on_the_attention_half() {
    let rig = Rig::new("watched", "claude", 0);
    let _watcher = super::cli::tmux_attached_client(&rig.sock, &rig.session)
        .expect("a control-mode client attaches");
    // The client must be LISTED on the pane before the send is asked to.
    let watched = (0..100).any(|_| {
        rig.tmux(&["list-clients", "-F", "#{pane_id}"])
            .1
            .contains(&rig.pane)
            || {
                std::thread::sleep(Duration::from_millis(50));
                false
            }
    });
    assert!(watched, "the watcher is listed on the pane");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "hello"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains(
            "ABANDONED — target stayed busy (human input or attention on the pane: client active "
        ),
        "{stderr}"
    );
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\""),
        "the diagnostic is journalled: {events}"
    );
    assert!(
        events.contains("human input or attention on the pane"),
        "the journal keeps the attention clause: {events}"
    );
}

/// The attention half reads a client's last INPUT: only a client younger than
/// `VIEW_GRACE` (4 s) counts, and a control-mode client's own commands do not
/// refresh it (probed on tmux 3.6 and 3.7b). On a loaded host the send starts
/// seconds after the watcher attached, so one attach goes stale before the
/// send samples. This keeps a FRESH control-mode client coming instead: a
/// thread attaches a new one every [`PUMP_EVERY`], keeps at most
/// [`PUMP_CLIENTS`] and ends each by its own handle. No key and no command ever
/// reaches a pane, so the composer the test judges stays untouched. Residual: a
/// host stall over 4 s that starves this thread or its tmux spawns lapses the
/// half, and the test then reads red on a loaded host (#234).
struct WatcherPump {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const PUMP_EVERY: Duration = Duration::from_millis(500);
const PUMP_CLIENTS: usize = 3;

impl WatcherPump {
    fn start(sock: PathBuf, session: String) -> Self {
        use std::sync::atomic::Ordering;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut clients = std::collections::VecDeque::new();
            while !flag.load(Ordering::Acquire) {
                if let Ok(client) = super::cli::tmux_attached_client(&sock, &session) {
                    clients.push_back(client);
                    // Dropping the handle kills and reaps exactly that child.
                    while clients.len() > PUMP_CLIENTS {
                        drop(clients.pop_front());
                    }
                }
                let until = Instant::now() + PUMP_EVERY;
                while Instant::now() < until && !flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            // Every client this thread started ends with the deque, by its handle.
            drop(clients);
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for WatcherPump {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Both halves true at once is its own state: a draft under a watcher's eye
/// names both, in the one observation.
#[test]
fn a_draft_under_a_watchers_eye_names_both_halves() {
    let rig = Rig::new("bothhalves", "claude", 0);
    assert!(
        rig.tmux(&["send-keys", "-t", &rig.pane, "-l", "half a question"])
            .0
    );
    assert!(
        rig.composer_reads_occupied(),
        "a draft in the box reads OCCUPIED"
    );
    let pump = WatcherPump::start(rig.sock.clone(), rig.session.clone());
    // The watcher must be LISTED on the pane before the send is asked to.
    let watched = await_evidence(WITNESS_WAIT, || {
        rig.tmux(&["list-clients", "-F", "#{pane_id}"])
            .1
            .contains(&rig.pane)
            .then_some(())
    });
    assert!(watched.is_some(), "the watcher is listed on the pane");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "hello"],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    // Every client the pump started is ended and reaped before the test judges.
    drop(pump);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains(
            "composer occupied: 13 content cells on 1 row and human input or attention on the pane: client active "
        ),
        "{stderr}"
    );
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\""),
        "the diagnostic is journalled: {events}"
    );
    assert!(
        events.contains("composer occupied and human input or attention on the pane"),
        "the journal keeps both halves: {events}"
    );
}

/// A body over the notice limit is NOT pasted: a pointer to the sender-owned
/// record crosses the pane instead, and only after the visible input rows
/// prove the exact staged bytes.
#[test]
fn an_oversize_body_crosses_the_pane_as_a_proven_notice() {
    let rig = Rig::new("notice", "claude", 0);
    let body = "y".repeat(9000);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", &body], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    let submitted = rig.submitted();
    assert!(
        submitted.len() <= 300,
        "a pointer crossed the pane, not the body: {} bytes",
        submitted.len()
    );
    assert!(
        submitted
            .starts_with("⟦ae:msg from tui⟧[-] LONG BODY 9022 B in your session dir: messages/")
            && submitted.ends_with(" — read it first ⟧-⟧"),
        "{submitted}"
    );
    // And the body itself is where the pointer says it is, in full.
    let events = rig.events();
    let body_file = events
        .split("\"body_file\":\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap_or_default();
    let name = Path::new(body_file)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    assert!(
        submitted.contains(&format!("messages/{name}")),
        "the pointer names the record the event names: {submitted} vs {body_file}"
    );
    assert_eq!(
        std::fs::read_to_string(body_file).unwrap_or_default(),
        format!("⟦ae:msg from tui⟧\n{body}")
    );
}

/// A pane whose agent has DIED is refused before anything is stored or
/// pasted — a stray Enter there would EXECUTE the message as a shell command.
#[test]
fn a_dead_agent_pane_is_refused_before_the_body_store() {
    let rig = Rig::new("dead", "claude", 0);
    assert!(
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "exec sh"])
            .0,
        "the agent dies and its pane drops to a shell"
    );
    rig.wait_for_shell();
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "would execute"], &[]);
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "ae: send to tui REFUSED — target pane is a shell, not a running agent (the agent process is gone). Nothing pasted; a stray Enter would EXECUTE the message as a shell command. Re-launch the agent, then re-send.\n"
    );
    assert!(
        !rig.dir.join("messages").exists(),
        "the guard is BEFORE the body store"
    );
    assert!(rig.events().is_empty());
}

/// AN IDLE INPUT BOX IS NOT AN INITIALIZED APPLICATION.
#[test]
fn a_codex_that_is_still_starting_is_not_ready_however_its_box_looks() {
    let rig = Rig::new("boot", "codex", 3);
    let server = rig.server();
    assert!(
        deliver::tool_initializing(&server, &rig.pane, InputModel::StyleDelimited),
        "the start-up rows are on screen"
    );
    assert!(
        !deliver::input_ready(&server, &rig.pane, InputModel::StyleDelimited),
        "provably still starting: NOT ready"
    );
    // The same screen tells a tool ae does not model nothing at all.
    assert!(
        !deliver::tool_initializing(&server, &rig.pane, InputModel::BorderDelimited),
        "the markers are codex's; nothing is claimed about any other tool"
    );
    let mut became_ready = false;
    for _ in 0..120 {
        if deliver::input_ready(&server, &rig.pane, InputModel::StyleDelimited) {
            became_ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(became_ready, "the settled box is ready");
    assert!(
        !deliver::tool_initializing(&server, &rig.pane, InputModel::StyleDelimited),
        "and the markers are gone"
    );
}

/// The delivery reaches a CODEX box too: a different ornament, a different
/// bottom bound (a blank row, not a border), same protocol.
#[test]
fn a_codex_box_takes_the_same_paste_and_confirms_it() {
    let rig = Rig::new("codex", "codex", 0);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "two", "words"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert_eq!(rig.submitted(), "⟦ae:msg from tui⟧\ntwo words");
    assert!(
        rig.events().contains("\"target\":\"tui\""),
        "{}",
        rig.events()
    );
}

/// The per-target lock is a real file lock, so an external `flock` on it and
/// this one exclude each other.
#[test]
fn a_held_target_lock_makes_the_delivery_wait_and_then_say_so() {
    let rig = Rig::new("lock", "claude", 0);
    let locks = rig.scratch.join("sessions").join(".locks");
    std::fs::create_dir_all(&locks).expect("the lock directory");
    let sanitized: String = rig
        .pane
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    let path = locks.join(format!("send-lock-{sanitized}"));
    // The delivery takes THIS path, so an uncontended send still lands.
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "uncontended"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert!(
        path.exists(),
        "the delivery locked the frozen per-target path: {}",
        path.display()
    );
    assert_eq!(rig.submitted(), "⟦ae:msg from tui⟧\nuncontended");
    assert!(!rig.session.is_empty());
}

/// A MESSAGE-less interrupt is two cancel keystrokes and one event: nothing
/// is pasted, so nothing is stored and there is no dead-pane question to ask.
#[test]
fn a_bare_interrupt_cancels_without_pasting_or_storing() {
    let rig = Rig::new("intbare", "claude", 0);
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    assert!(
        rig.dir.join("messages").metadata().is_err(),
        "a bare cancel stores no recovery body"
    );
    assert!(
        rig.events()
            .contains("\"action\":\"interrupt\",\"target\":\"tui\""),
        "{}",
        rig.events()
    );
    assert!(
        !rig.events().contains("body_file"),
        "and points at no record: {}",
        rig.events()
    );
}

/// A message interrupt reaches the pane UNFRAMED — a control action is not
/// transcript chat — and does not wait for a quiet input box, which is the
/// whole point of interrupting.
#[test]
fn a_message_interrupt_lands_marked_as_control_not_peer_chat_even_with_a_draft_in_the_box() {
    let rig = Rig::new("intmsg", "claude", 0);
    assert!(
        rig.tmux(&["send-keys", "-t", &rig.pane, "-l", "mid-generation draft"])
            .0
    );
    for _ in 0..100 {
        if deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "try", "another", "way"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    let submitted = rig.submitted();
    assert!(
        submitted.ends_with("try another way"),
        "the message arrived: {submitted:?}"
    );
    let marker = ae::provenance::interrupt("tui");
    assert!(
        submitted.ends_with(&format!("{marker}\ntry another way")),
        "the message arrives under its control-action marker, past the draft: {submitted:?}"
    );
    assert!(
        !submitted.contains("⟦ae:msg from"),
        "and never borrows the peer envelope: {submitted:?}"
    );
    assert!(
        rig.events().contains("\"action\":\"interrupt\",\"target\":\"tui\",\"summary\":\"try another way\",\"body_file\":"),
        "the summary is the message as typed, and the record is beside it: {}",
        rig.events()
    );
}

/// A message interrupt to a pane whose agent has DIED is refused with the
/// send's own guard: a paste plus Enter into a shell EXECUTES it.
#[test]
fn a_message_interrupt_to_a_dead_pane_is_refused() {
    let rig = Rig::new("intdead", "claude", 0);
    assert!(
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "exec sh"])
            .0
    );
    rig.wait_for_shell();
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "would", "execute"], &[]);
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "ae: interrupt of tui REFUSED — target pane is a shell, not a running agent; a stray Enter would EXECUTE the message as a shell command. Re-launch the agent, then re-send.\n"
    );
    assert!(rig.events().is_empty());
    // A BARE interrupt of the same pane is fine: nothing is pasted there.
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
}

/// The argv refusals, and a target that does not resolve.
#[test]
fn interrupt_refuses_exactly_and_records_nothing_for_a_refusal() {
    let rig = Rig::new("intref", "claude", 0);
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &[], &[]);
    assert_eq!((code, stderr.as_str()), (Some(2), ae::interrupt::USAGE));
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["nobody", "x"], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(
        stderr,
        "Error: agent 'nobody' not found in session 'dlintref'\n"
    );
    assert!(rig.events().is_empty());
    assert!(rig.submitted().is_empty());
}

/// A BODY NEVER OUTLIVES ITS DELIVERY IN THE SERVER'S BUFFER STACK.
#[test]
fn a_paste_that_fails_after_the_load_leaves_no_buffer_behind() {
    let rig = Rig::new("leak", "claude", 0);
    let server = rig.server();
    let live = deliver::stage_and_paste(
        &server,
        "ae-send-probe",
        b"LIVE-BODY",
        &rig.pane,
        deliver::VoiceGate::OPEN,
    );
    assert_eq!(live, Ok(()), "a live pane takes the paste");
    let (_, buffers) = rig.tmux(&["list-buffers", "-F", "#{buffer_name}"]);
    assert!(
        !buffers.contains("ae-send-probe"),
        "a successful paste consumes its buffer: {buffers:?}"
    );

    // The server must OUTLIVE the pane: killing the last pane exits the server,
    // and then the load itself fails (nothing staged, nothing to leak).
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "keepalive", "sleep", "60"])
            .0,
        "a second session holds the server up"
    );
    assert!(
        rig.tmux(&["kill-pane", "-t", &rig.pane]).0,
        "the target dies"
    );
    let dead = deliver::stage_and_paste(
        &server,
        "ae-send-probe",
        b"SENSITIVE-BODY-MARKER",
        &rig.pane,
        deliver::VoiceGate::OPEN,
    );
    assert_eq!(
        dead,
        Err(deliver::StageFailure::Paste),
        "the paste must fail on a dead pane"
    );
    let (_, buffers) = rig.tmux(&["list-buffers", "-F", "#{buffer_name}"]);
    assert!(
        !buffers.contains("ae-send-probe"),
        "a failed paste must delete what it staged: {buffers:?}"
    );
}

/// The paste-and-Enter SINK has three entry shapes and its guards are NOT
/// uniform. This table is the CURRENT TRUTH, gaps included — it is not a
/// refactor plan, and it must not be "fixed" into one:
///
/// | shape            | pane-alive (proof currency)    | Unproven ->                  | target-lock | quiet-gate | composed+proof | submit-verify |
/// |------------------|--------------------------------|------------------------------|-------------|------------|----------------|---------------|
/// | Send             | pre-lock ONLY                  | DELIVER (standing fail-open) | yes         | YES        | no             | modelled / Unknown |
/// | Interrupt        | pre-lock ONLY                  | DELIVER                      | yes         | no         | no             | same |
/// | Launch, modelled | pre-lock ONLY (inherited gap)  | DELIVER (inherited)          | yes         | no         | no (the CALLER's `InputModel` owns it) | modelled |
/// | Launch, unmodel  | pre-lock + under-lock re-proof | REFUSE (`Failure::Unproven`) | yes         | no         | YES (probe, liveness, composed screen) | Unknown |
///
/// PINNED AS THEY ARE: Interrupt is quiet-ungated; Launch skips the quiet
/// gate; and pane-alive is PROOF-CURRENT ONLY FOR AN UNMODELLED LAUNCH — Send,
/// Interrupt and a modelled Launch prove liveness once, BEFORE the lock
/// and never again (inherited, not fixed here). Unproven (a shell foreground
/// ae cannot attribute to a live agent) DELIVERS on those rows and
/// REFUSES at the under-lock Launch. A modelled pane's readiness answers
/// through `InputModel` in its caller, never here. LIVE below: pane-alive for
/// every shape and both models, the quiet asymmetry, the composed asymmetry.
/// NOT live: the target lock (its wait is two minutes; the failure shape is
/// pinned elsewhere) and proof-currency (tests/it/spawn.rs exercises it under
/// a held lock, both the Dead and the Unproven arm).
#[test]
fn every_path_into_the_paste_sink_carries_its_declared_guards() {
    use deliver::{Failure, Shape};

    let short = Duration::from_millis(50);
    let rig = Rig::with_mode("guards", "claude", 0, "queued");
    let rewrite_meta = |tool: &str| {
        std::fs::write(
            rig.dir.join("meta"),
            format!(
                "session={}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=tui\nagent_bin.main={tool}\n",
                rig.session,
                rig.sock.display()
            ),
        )
        .unwrap();
    };
    let send = |shape, composed, defer| -> Result<deliver::Delivered, Failure> {
        let server = rig.server();
        let mut err = Vec::new();
        let request = deliver::Request {
            dir: &rig.dir,
            server: &server,
            pane: &rig.pane,
            logged_target: "tui",
            target_session: &rig.session,
            pane_slot: "main",
            own_session: &rig.session,
            action: "send",
            reference: "guards-probe",
            actor: "",
            body: "guard probe",
            shape,
            defer,
            composed,
        };
        deliver::deliver(&request, &mut err).expect("deliver writes only on i/o faults")
    };

    // Interrupt takes the busy-less lane and leaves the fake in its QUEUED
    // state; typing then replaces that frame with a plain draft, which is
    // the busy box for the two shapes that ARE quiet-gated (a BARE
    // affordance reads Idle since deliver-queued, so the queued frame alone
    // no longer gates here).
    assert!(send(Shape::Interrupt, Composed::NONE, short).is_ok());
    assert!(
        rig.tmux(&["send-keys", "-t", &rig.pane, "-l", " plus more"])
            .0
    );
    // The sensor must SEE it before the gated shapes are asked to, as in
    // the draft test above: the polled reading is the proof.
    let seen = (0..100).any(|_| {
        deliver::input_busy(&rig.server(), &rig.pane, InputModel::BorderDelimited) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(seen, "the typed draft reads OCCUPIED");
    assert!(matches!(
        send(Shape::Send, Composed::NONE, short),
        Err(Failure::Abandoned {
            held: deliver::DeferHeld::ComposerOccupied
        })
    ));
    assert!(
        send(Shape::Launch, Composed::NONE, short).is_ok(),
        "Launch skips the quiet gate"
    );

    // The composed under-lock recheck is an UNMODELLED Launch ONLY, and the
    // meta row is the classifier's first answer, exactly as in a real seat.
    rewrite_meta("gemini");
    assert!(matches!(
        send(Shape::Launch, Composed::NONE, short),
        Err(Failure::NotComposed { .. })
    ));
    rewrite_meta("claude");
    assert!(
        send(Shape::Launch, Composed::NONE, short).is_ok(),
        "a modelled Launch never runs the composed recheck"
    );

    // The pane-alive guard is PRE-model and covers every shape: the agent dies
    // and the pane drops to a shell.
    rewrite_meta("gemini");
    assert!(
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "exec sh"])
            .0,
        "the agent dies and its pane drops to a shell"
    );
    rig.wait_for_shell();
    for shape in [Shape::Send, Shape::Interrupt, Shape::Launch] {
        assert!(
            matches!(send(shape, Composed::NONE, short), Err(Failure::DeadPane)),
            "{shape:?} must refuse a dead pane"
        );
    }
    rewrite_meta("claude");
    assert!(
        matches!(
            send(Shape::Send, Composed::NONE, short),
            Err(Failure::DeadPane)
        ),
        "and the same guard holds for a modelled row"
    );
}

// ---- R10: the guarded operation ---------------------------------------------
// Pins for `deliver::deliver_guarded`, driven in-process. Every call matches
// the `Result` — never `?` (pinned against this file).

impl Rig {
    /// A guarded request against this rig's pane.
    fn guarded<'a>(
        &'a self,
        server: &'a ServerId,
        text: &'a str,
        defer: Duration,
    ) -> deliver::GuardedRequest<'a> {
        deliver::GuardedRequest {
            dir: &self.dir,
            server,
            pane: &self.pane,
            pane_slot: "main",
            target_session: &self.session,
            own_session: &self.session,
            model: InputModel::BorderDelimited,
            text,
            defer,
        }
    }

    /// The pane's send-lock path, as `lock_target` derives it.
    fn send_lock_path(&self) -> PathBuf {
        let sanitized = self
            .pane
            .replace(|ch: char| !ch.is_ascii_alphanumeric(), "_");
        self.scratch
            .join("sessions")
            .join(".locks")
            .join(format!("send-lock-{sanitized}"))
    }

    /// The session's lifecycle-lock path, as `lifecycle::lock` derives it.
    fn lifecycle_lock_path(&self) -> PathBuf {
        self.scratch
            .join("sessions")
            .join(format!(".lifecycle.{}.lock", self.session))
    }
}

/// Take the lifecycle lock at `path`, mapping any refusal to the
/// caller-owned leg — the shape the C2b verb's `prove` takes.
fn prove_lock(path: &Path, wait: Duration) -> Result<std::fs::File, deliver::Leg> {
    ae::store::lock(path, wait).map_err(|_| deliver::Leg::LifecycleLocked)
}

fn lock_is_free(path: &Path) -> bool {
    ae::store::lock(path, Duration::ZERO).is_ok()
}

#[test]
fn a_held_send_lock_delays_the_guarded_run_before_the_lifecycle_lock() {
    // R10 order pin: a held send-lock delays the run BEFORE the lifecycle
    // lock is taken — the lifecycle path stays acquirable meanwhile.
    let rig = Rig::new("guardlock", "claude", 0);
    let server = rig.server();
    std::fs::create_dir_all(rig.send_lock_path().parent().expect("a locks root"))
        .expect("a locks root");
    let held = ae::store::lock(&rig.send_lock_path(), Duration::ZERO).expect("the foreign hold");
    let called = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
            deliver::deliver_guarded(&request, || {
                called.store(true, std::sync::atomic::Ordering::SeqCst);
                prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
            })
        });
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !called.load(std::sync::atomic::Ordering::SeqCst),
            "prove must not run while the send-lock is held"
        );
        let free = lock_is_free(&rig.lifecycle_lock_path());
        assert!(free, "acquirable meanwhile");
        drop(held);
        let done = running.join().expect("the run finishes");
        let proved = called.load(std::sync::atomic::Ordering::SeqCst);
        assert!(proved, "prove runs once the send-lock releases");
        assert!(matches!(done, Ok(deliver::Outcome::Sent(_))), "{done:?}");
    });
}

#[test]
fn a_seat_dead_to_shell_after_step_1_is_refused_pre_paste() {
    // R10 pin: the process exits to a shell DURING the run, identity still
    // matches — the under-lock probe refuses pre-paste, NOTHING typed.
    let rig = Rig::new("guardshell", "claude", 0);
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
    let done = deliver::deliver_guarded(&request, || {
        assert!(
            rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "exec sh"])
                .0,
            "the agent dies to a shell under the lock"
        );
        rig.wait_for_shell();
        prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
    });
    assert!(
        matches!(done, Ok(deliver::Outcome::Skipped(deliver::Leg::Dead))),
        "{done:?}"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter reached the shell");
    assert!(
        std::fs::read_to_string(&rig.received)
            .unwrap_or_default()
            .is_empty(),
        "nothing submitted"
    );
    let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(!screen.contains("/compact"), "nothing typed: {screen}");
}

#[test]
fn a_composer_busy_between_step_1_and_3_skips_at_once() {
    // R10 pin: the composer turns busy between step 1 and step 3 — one
    // snapshot refuses at once, no wait. A loop would burn the 30 s deferral.
    // "At once" is pinned against that deferral, never against a raw limit that
    // load can break: the time from the proof's return to the refusal must stay
    // under a bound that scales with this host's measured cost of ONE snapshot
    // and is capped below the deferral a looping refusal would burn (#234).
    let rig = Rig::new("guardbusy", "claude", 0);
    let server = rig.server();
    let deferral = Duration::from_secs(30);
    let snapshot = rig.snapshot_cost();
    let bound = (snapshot * 50).clamp(Duration::from_secs(5), Duration::from_secs(25));
    let request = rig.guarded(&server, "/compact", deferral);
    let proved = std::cell::Cell::new(None);
    let done = deliver::deliver_guarded(&request, || {
        assert!(
            rig.tmux(&["send-keys", "-t", &rig.pane, "-l", "a half-typed draft"])
                .0,
            "the composer turns busy under the lock"
        );
        assert!(
            rig.composer_reads_occupied(),
            "the snapshot must see the draft"
        );
        let held = prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO);
        proved.set(Some(Instant::now()));
        held
    });
    let after_proof = proved.get().map(|at| at.elapsed());
    assert!(
        matches!(
            done,
            Ok(deliver::Outcome::Skipped(deliver::Leg::Busy {
                held: deliver::DeferHeld::ComposerOccupied
            }))
        ),
        "{done:?}"
    );
    let after_proof = after_proof.expect("the proof ran under the lock");
    assert!(
        after_proof < bound,
        "no wait, at once: {after_proof:?} from the proof to the refusal, bound {bound:?} \
         (one snapshot costs {snapshot:?}, the deferral to burn is {deferral:?})"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter over the draft");
}

#[test]
fn a_fifo_at_the_meta_path_leaves_the_critical_section_unaffected() {
    // R10 pin: under the lock the meta is read ONLY by the address guard's
    // no-follow reproof, which classifies the node before any open — a FIFO
    // at the meta path would block a plain open forever. The FIFO is damage:
    // a bounded safe refusal, no key. Bounded 30 s, then rescue-or-fail.
    let rig = Rig::new("guardfifo", "claude", 0);
    let (done_send, done_recv) = std::sync::mpsc::channel();
    let dir = rig.dir.clone();
    let server = rig.server();
    let pane = rig.pane.clone();
    let session = rig.session.clone();
    let lock_path = rig.lifecycle_lock_path();
    let meta = rig.dir.join("meta");
    let stash = rig.dir.join("meta.stash");
    std::thread::spawn(move || {
        let request = deliver::GuardedRequest {
            dir: &dir,
            server: &server,
            pane: &pane,
            pane_slot: "main",
            target_session: &session,
            own_session: &session,
            model: InputModel::BorderDelimited,
            text: "/compact",
            defer: Duration::from_secs(5),
        };
        let done = deliver::deliver_guarded(&request, || {
            std::fs::rename(&meta, &stash).expect("the meta stashes");
            super::cli::mkfifo(&meta);
            prove_lock(&lock_path, Duration::ZERO)
        });
        let _ = done_send.send(done);
    });
    let first = done_recv.recv_timeout(Duration::from_secs(30));
    if first.is_err() {
        if let Ok(mut fifo) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(rig.dir.join("meta"))
        {
            let _ = std::io::Write::write_all(&mut fifo, b"session=garbage\n");
        }
        let _ = done_recv.recv_timeout(Duration::from_secs(30));
        panic!("the critical section blocked on the meta FIFO");
    }
    let outcome = first.expect("the first wait succeeded");
    assert!(
        matches!(
            outcome,
            Ok(deliver::Outcome::Skipped(deliver::Leg::Mismatch))
        ),
        "{outcome:?}"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter after the refused reproof");
}

/// Restart the rig's server VERBOSE: the server log then records every
/// client's lifecycle for the count pin. Pane and stamps rebuilt; the meta
/// keeps naming the same socket path.
fn restart_verbose(rig: &mut Rig) {
    assert!(rig.tmux(&["kill-server"]).0, "the plain server dies");
    // `kill-server` answers before the old server has exited, and until then
    // that server accepts and closes every client: a `new-session` that
    // reaches it fails with `server exited unexpectedly`. With the path
    // unlinked, the client cannot reach it and starts a new server there.
    let unlinked = std::fs::remove_file(&rig.sock);
    assert!(
        unlinked.is_ok(),
        "the old socket path unlinks: {unlinked:?}"
    );
    let command = format!(
        "exec perl {}/faketui.pl {} {} 400 claude 0 ",
        rig.scratch.display(),
        rig.received.display(),
        rig.enters.display()
    );
    let mut tail = vec![
        "-v",
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-x",
        "400",
        "-y",
        "40",
        "-s",
    ];
    tail.push(&rig.session);
    tail.push(&command);
    let started = rig.tmux_output(&tail);
    assert!(started.succeeded, "the verbose server starts: {started:?}");
    rig.pane = first_pane(
        |args| rig.tmux(args),
        &["-s", "-t", &rig.session],
        Instant::now() + SETUP_WAIT,
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"])
            .0
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "tui"])
            .0
    );
    rig.settle();
}

/// The verbose server's log — exactly one, started by [`restart_verbose`].
fn server_log(scratch: &Path) -> Option<PathBuf> {
    let found: Vec<PathBuf> = std::fs::read_dir(scratch)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.display().to_string().contains("tmux-server-"))
        .collect();
    if found.len() == 1 {
        found.into_iter().next()
    } else {
        None
    }
}

#[test]
fn the_critical_section_bills_three_calls_per_enter() {
    // R10 pin: over a live seat steps 3+4 are ONE pane probe, ONE busy
    // capture, ONE client list, the address guard's reproof — the target
    // viewer read, the pane's session identity and its session-name lookup —
    // load, the recording gate's capture, paste, the gate's capture before the
    // first Enter, then one liveness probe, one send and one capture PER Enter
    // (the gate reads that same capture before a retry Enter) — COUNTED as
    // the clients the verbose server accepted after `prove` checkpoints the
    // log offset, never wall time. Verdict is any Sent; the count relation
    // is the claim. Both locks release.
    //
    // Why the server log and not a socket proxy: tmux clients pass stdio
    // fds over the socket, and a byte relay without recvmsg leaks the
    // client's stdout write-end into this process — `output()` then blocks
    // forever on a self-held pipe (measured). std has no recvmsg.
    // Marker verified on tmux 3.7b; a rename fails loudly, never silently.
    let mut rig = Rig::new("guardcount", "claude", 0);
    restart_verbose(&mut rig);
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
    let log = server_log(&rig.scratch).expect("one server log");
    let mark = std::cell::Cell::new(0usize);
    let done = deliver::deliver_guarded(&request, || {
        mark.set(std::fs::read(&log).expect("the log reads").len());
        prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
    });
    assert!(matches!(done, Ok(deliver::Outcome::Sent(_))), "{done:?}");
    // Ten calls are fixed; every Enter bills one liveness probe, one send and
    // one submit capture. The actual TUI receipt must match the billed count.
    // BIRTHS, not frees: tmux logs `new client` on accept, before the client
    // can finish, so a call made before `prove` is always logged before the
    // mark. `free client` is deferred one server loop past the client's exit,
    // so under load the pre-lock list-clients' free landed AFTER the mark —
    // one extra (measured on tmux 3.7b). The TUI's receipt can lag the count
    // under load, so wait in the bounded loop for all billed Enters.
    let mut born = 0;
    let mut steady = 0;
    for _ in 0..600 {
        let bytes = std::fs::read(&log).expect("the log reads");
        let now = String::from_utf8_lossy(&bytes[mark.get()..])
            .matches("new client")
            .count();
        steady = if now == born { steady + 1 } else { 0 };
        born = now;
        if matches!(born, 13 | 16 | 19) && steady >= 5 && rig.enter_count() == (born - 10) / 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let enters = rig.enter_count();
    assert!(
        matches!(born, 13 | 16 | 19),
        "ten fixed, then liveness probe + send + capture per Enter: born={born} enters={enters}"
    );
    assert_eq!(
        enters,
        (born - 10) / 3,
        "billed Enters must match the TUI receipt: born={born} enters={enters}"
    );
    let free_send = lock_is_free(&rig.send_lock_path());
    let free_life = lock_is_free(&rig.lifecycle_lock_path());
    assert!(free_send, "the send-lock releases");
    assert!(free_life, "the lifecycle lock releases");
}

#[test]
fn the_verbose_server_starts_while_the_killed_server_is_still_exiting() {
    // `kill-server` answers before the old server has exited. A job started by
    // its `session-closed` hook holds it there until `release` appears, the
    // rig drops its scratch, or at least 60 s pass: the window that load opens
    // by itself, held open.
    let mut rig = Rig::new("guardexit", "claude", 0);
    let release = rig.scratch.join("release");
    let ended = rig.scratch.join("job-ended");
    let hold = format!(
        "run-shell 'n=0; while [ -d \"{}\" ] && [ ! -e \"{}\" ] && [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done; : > \"{}\"'",
        rig.scratch.display(),
        release.display(),
        ended.display()
    );
    assert!(
        rig.tmux(&["set-hook", "-g", "session-closed", &hold]).0,
        "the plain server takes the hook"
    );
    restart_verbose(&mut rig);
    assert!(
        !ended.exists(),
        "the job still held the old server when the restart returned"
    );
    assert!(std::fs::write(&release, "").is_ok(), "the release file");
    assert!(
        await_evidence(WITNESS_WAIT, || ended.exists().then_some(())).is_some(),
        "the job never ran, so nothing held the old server"
    );
}

#[test]
fn an_unobservable_submit_socket_is_enter_failed_never_unknown() {
    // R10/R5: the first Enter cannot be sent to this missing socket.
    // The separate live-transport test proves a send-key refusal independently.
    let sock = PathBuf::from("/tmp/aedl.dead-server-guard/sock");
    let server = ServerId::Selected(Selector::Socket(sock));
    let done = deliver::submit_bounded(
        &server,
        "%9",
        (InputModel::BorderDelimited, deliver::VoiceGate::OPEN),
    );
    assert!(matches!(done, Err(deliver::EnterFailed)), "{done:?}");
}

#[test]
fn a_prove_leg_skips_with_the_send_lock_released() {
    // R10 pin: the caller's identity proof refuses — the leg skips, the
    // send-lock releases with the scope, the lifecycle lock was never taken.
    let rig = Rig::new("guardleg", "claude", 0);
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
    let done = deliver::deliver_guarded(&request, || Err(deliver::Leg::Vacant));
    assert!(
        matches!(done, Ok(deliver::Outcome::Skipped(deliver::Leg::Vacant))),
        "{done:?}"
    );
    let free_send = lock_is_free(&rig.send_lock_path());
    let free_life = lock_is_free(&rig.lifecycle_lock_path());
    assert!(free_send, "the send-lock releases");
    assert!(free_life, "never taken");
}

#[test]
fn a_warming_frame_after_the_guarded_first_enter_prevents_a_retry_enter() {
    // D54 pin: the bounded submit of the guarded operation reads the
    // recording gate on each verification capture. A dictation that starts
    // after the first Enter ends the submit staged, with no retry Enter.
    let idle = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    let staged = idle.replace("❯\u{a0}", "❯\u{a0}/compact");
    assert_ne!(staged, idle, "the fixture prompt row is `❯` NBSP");
    let warming = staged.replace(" · ← for agents", " · keep holding…");
    assert_ne!(
        warming, staged,
        "the fixture mode row ends in the agents hint"
    );
    let rig = Rig::with_frame("guard-warm", "claude", idle);
    rig.arm_frame("onpaste", &staged);
    rig.arm_frame("onenter", &warming);
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
    let done = deliver::deliver_guarded(&request, || {
        prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
    });
    rig.frame_barrier();
    assert!(
        matches!(
            done,
            Ok(deliver::Outcome::Sent(deliver::SubmitState::StillStaged))
        ),
        "{done:?}"
    );
    assert!(
        rig.transitions().contains("onenter\n"),
        "the first Enter really started warming"
    );
    assert_eq!(rig.enter_count(), 1, "no retry Enter while warming");
    assert!(
        lock_is_free(&rig.send_lock_path()),
        "the send-lock releases"
    );
}

#[test]
fn an_accepted_retry_enter_is_verified_again_and_is_no_refused_enter() {
    // A live seat takes every Enter but keeps the text in its box: the guarded
    // submit presses once and retries twice, and its verdict is what the box
    // still shows. Only an Enter that could not be sent is `EnterFailed`.
    let rig = Rig::with_mode("guardretry", "claude", 0, "swallow");
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::from_secs(5));
    let done = deliver::deliver_guarded(&request, || {
        prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
    });
    assert!(
        matches!(
            done,
            Ok(deliver::Outcome::Sent(deliver::SubmitState::StillStaged))
        ),
        "{done:?}"
    );
    // The TUI's receipt can lag the verdict under load.
    for _ in 0..100 {
        if rig.enter_count() >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(rig.enter_count(), 3, "the first Enter and two retries");
    assert!(rig.submitted().is_empty(), "the box kept the text");
}

#[test]
fn the_guarded_operation_is_pinned_against_its_own_source() {
    // R10 pins asked of the source text, doors-style.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let product = std::fs::read_to_string(root.join("src/l3_services/deliver.rs"))
        .expect("the product source");
    // No guard is implemented twice. (`pane_agent_is_dead` is the design's
    // name for what main calls `pane_liveness_at` — pinned under its real
    // name.)
    for owner in [
        "fn pane_liveness_at(",
        "fn wait_for_quiet(",
        "fn quiet_held(",
        "fn recently_viewed(",
        "fn input_busy(",
    ] {
        assert_eq!(product.match_indices(owner).count(), 1, "{owner}");
    }
    // The operation calls those owners, and its submit maps — never `?`.
    // The under-lock snapshot reads through the one `quiet_held` owner, which
    // is where `input_busy`'s occupancy read and `recently_viewed` meet.
    let op = product
        .find("pub fn deliver_guarded(")
        .expect("the operation");
    let end = product.find("pub fn submit_bounded(").expect("the submit");
    let body = &product[op..end];
    for call in [
        "pane_liveness_at(",
        "wait_for_quiet(",
        "quiet_held(",
        "observe_pane_probe(",
        "stage_and_paste(",
        "submit_bounded(",
        ".map(Outcome::Sent)",
    ] {
        assert!(body.contains(call), "{call}");
    }
    // The lifecycle lock releases before the send-lock — explicit drops, in
    // order, on the single exit.
    let drop_lifecycle = body.find("drop(lifecycle_lock);").expect("the (5) drop");
    let drop_send = body.find("drop(send_lock);").expect("the (6) drop");
    assert!(drop_lifecycle < drop_send, "lifecycle first");
    // The operation's call is never `?`-propagated — every call site in this
    // file matches the `Result` instead.
    let pins = std::fs::read_to_string(root.join("tests/it/deliver.rs")).expect("the pins");
    for (idx, line) in pins.lines().enumerate() {
        if line.contains("deliver_guarded(&") {
            let n = idx + 1;
            assert!(!line.contains('?'), "line {n}: {line}");
        }
    }
}

const HUMAN_AGY: &str = include_str!("../fixtures/agy-composer/agy-trust-modal-frame.txt");
const HUMAN_CLAUDE: &str = include_str!("../fixtures/claude-trust/claude-trust-modal-200x50.txt");
const HUMAN_REQUEST: &str = "ae-20261007T000000Z-22422422";

impl Rig {
    fn with_frame(tag: &str, tool: &str, frame: &str) -> Self {
        Self::with_mode_frame(tag, tool, 0, "frame", Some(frame))
    }

    // The terminal acknowledges after draining stdin and redrawing the supplied
    // frame. This makes zero-byte evidence causal, without a sleep or pane poll.
    fn frame_barrier(&self) {
        let control = self.scratch.join("control");
        assert!(
            std::fs::write(control.with_extension("drain"), "drain").is_ok(),
            "setup: drain request"
        );
        let channel = control.with_extension("ack");
        assert!(self.tmux(&["wait-for", &channel.to_string_lossy()]).0);
    }

    fn wire(&self) -> Vec<u8> {
        self.frame_barrier();
        match std::fs::read(self.received.with_extension("wire")) {
            Ok(wire) => wire,
            Err(error) => panic!("setup: wire receipt: {error}"),
        }
    }

    fn human_refusal(stderr: &str, question: &str) {
        assert!(
            stderr.to_lowercase().contains("human") && stderr.contains(question),
            "named human-only refusal: {stderr}"
        );
    }

    fn abandoned_since(&self, before: &str) {
        let events = self.events();
        let Some(delta) = events.strip_prefix(before) else {
            panic!("append-only ledger");
        };
        assert!(
            delta.contains("\"action\":\"delivery-abandoned\"")
                && delta.to_lowercase().contains("human"),
            "durable refusal: {delta}"
        );
        for action in ["ask", "review", "reply", "send", "interrupt"] {
            assert!(
                !delta.contains(&format!("\"action\":\"{action}\"")),
                "no successful delivery or request transition: {delta}"
            );
        }
    }

    fn arm_frame(&self, when: &str, frame: &str) {
        assert!(
            std::fs::write(self.scratch.join("control").with_extension(when), frame).is_ok(),
            "setup: armed frame"
        );
    }

    fn transitions(&self) -> String {
        self.frame_barrier();
        match std::fs::read_to_string(self.scratch.join("control.transitions")) {
            Ok(transitions) => transitions,
            Err(error) => panic!("setup: transitions: {error}"),
        }
    }

    fn seed_human_request(&self) {
        let event = format!(
            "{{\"ts\":\"2026-10-07T00:00:00Z\",\"actor\":\"tui\",\"action\":\"ask\",\"target\":\"tui\",\"ref\":\"{HUMAN_REQUEST}\",\"actor_slot\":\"main\",\"actor_session\":\"{}\",\"target_slot\":\"main\",\"target_session\":\"{}\",\"summary\":\"independent pending request\"}}\n",
            self.session, self.session
        );
        assert!(
            ae::store::open(&self.dir).append_event(&event).is_ok(),
            "setup: pending request event"
        );
        let Some(request) = ae::reply::find(&self.dir, HUMAN_REQUEST) else {
            panic!("setup: pending request missing");
        };
        assert_eq!(
            request.status,
            ae::requests::Status::Pending,
            "setup: a real pending request"
        );
    }
}

#[test]
fn human_prompts_refuse_helpers_without_keys_or_request_state_changes() {
    for (tool, frame, question) in [("agy", HUMAN_AGY, "Do you trust")] {
        for verb in [
            ae::cli::SEND,
            ae::cli::ASK,
            ae::cli::REVIEW,
            ae::cli::REPLY,
            ae::cli::INTERRUPT,
        ] {
            let rig = Rig::with_frame(&format!("hp-{tool}-{verb}"), tool, frame);
            rig.seed_human_request();
            let before = rig.events();
            let target = if verb == ae::cli::REPLY {
                HUMAN_REQUEST
            } else {
                "tui"
            };
            let (code, stderr) = rig.run(
                verb,
                &[target, "human-prompt acceptance"],
                &[("AE_SEND_DEFER_SEC", "0")],
            );
            assert_eq!(code, Some(1), "{tool}/{verb}: {stderr}");
            Rig::human_refusal(&stderr, question);
            assert!(
                rig.wire().is_empty(),
                "NO bytes, including paste/Escape/Enter"
            );
            assert_eq!(rig.enter_count(), 0, "no modal choice was submitted");
            rig.abandoned_since(&before);
            assert_eq!(
                ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
                ae::requests::Status::Pending,
                "refused reply leaves request pending"
            );
        }
    }
}

#[test]
fn human_prompts_stop_every_paste_shape_before_the_first_key() {
    for (tool, frame, question) in [
        ("claude", HUMAN_CLAUDE, "Quick safety check:"),
        (
            "claude",
            include_str!("../fixtures/claude-trust/claude-trust-modal-39x23.txt"),
            "Quick safety check:",
        ),
        ("agy", HUMAN_AGY, "Do you trust"),
    ] {
        let rig = Rig::with_frame(&format!("hp-shapes-{tool}"), tool, frame);
        let server = rig.server();
        for shape in [
            deliver::Shape::Send,
            deliver::Shape::Interrupt,
            deliver::Shape::Launch,
        ] {
            let request = deliver::Request {
                dir: &rig.dir,
                server: &server,
                pane: &rig.pane,
                logged_target: "tui",
                target_session: &rig.session,
                pane_slot: "main",
                own_session: &rig.session,
                action: "acceptance",
                reference: "",
                actor: "tui",
                body: "must not enter a modal",
                shape,
                defer: Duration::ZERO,
                composed: Composed::NONE,
            };
            let mut err = Vec::new();
            let result = deliver::deliver(&request, &mut err).unwrap();
            let stderr = String::from_utf8(err).unwrap();
            assert!(result.is_err(), "{tool}/{shape:?}");
            Rig::human_refusal(&stderr, question);
            assert!(rig.wire().is_empty(), "{tool}/{shape:?}: no input at all");
        }
    }
}

#[test]
fn human_prompt_guard_preserves_clear_composers_and_quoted_modal_text() {
    for (tool, clear, modal) in [
        (
            "claude",
            include_str!("../fixtures/harness-state/claude-idle-167x40.txt"),
            include_str!("../fixtures/claude-trust/claude-trust-modal-80x24.txt"),
        ),
        (
            "agy",
            include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt"),
            HUMAN_AGY,
        ),
    ] {
        let clear = if tool == "claude" {
            // Matching observed 80-column borders, exactly the three-row
            // empty composer. Modal title and complete choice stay in-window.
            clear.lines().skip(3).take(3).collect::<Vec<_>>().join("\n")
        } else if tool == "agy" {
            // Only the observed four-row composer tail: the historical
            // question must remain inside the measured 15-row window.
            clear
                .trim_end()
                .lines()
                .skip(7)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            clear.trim_end().to_owned()
        };
        let frame = format!("Quoted historical modal:\n{}\n{clear}", modal.trim_end());
        let (window, question) = if tool == "claude" {
            (20, "Quick safety check:")
        } else {
            (15, "Do you trust")
        };
        assert!(
            frame
                .lines()
                .rev()
                .take(window)
                .any(|row| row.contains(question)),
            "historical question is INSIDE detector window, not truncated away"
        );
        if tool == "claude" {
            assert!(
                frame
                    .lines()
                    .rev()
                    .take(window)
                    .any(|row| row.contains("Accessing workspace:")),
                "required title is also INSIDE window: exclusion must be load-bearing"
            );
        }
        assert!(
            ae::watchdog::human_prompt_class(modal, tool).is_some(),
            "load-bearing positive classifier control: {tool}"
        );
        assert!(
            ae::watchdog::human_prompt_class(&frame, tool).is_none(),
            "transcript modal above clear composer is not live: {tool}"
        );
        let rig = Rig::with_frame(&format!("hp-clear-{tool}"), tool, &frame);
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "normal delivery"],
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        assert_eq!(code, Some(0), "normal composer: {tool}: {stderr}");
        assert!(
            rig.submitted().ends_with("normal delivery"),
            "real submitted body"
        );
        assert!(
            !rig.wire().is_empty(),
            "same terminal recorder sees successful input"
        );
        assert_eq!(rig.enter_count(), 1, "one normal submit");
    }
}

#[test]
fn human_prompt_appearing_after_guarded_initial_sample_is_not_pasted_into() {
    let clear = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    let rig = Rig::with_frame("hp-late", "claude", clear);
    let server = rig.server();
    let request = rig.guarded(&server, "/compact", Duration::ZERO);
    let done = deliver::deliver_guarded(&request, || {
        std::fs::write(rig.scratch.join("control"), HUMAN_CLAUDE).unwrap();
        rig.frame_barrier();
        prove_lock(&rig.lifecycle_lock_path(), Duration::ZERO)
    });
    let held = match done.unwrap() {
        deliver::Outcome::Skipped(deliver::Leg::Busy { held }) => held,
        other => panic!("late prompt must refuse distinctly: {other:?}"),
    };
    assert!(
        held.describe().to_lowercase().contains("human"),
        "a known modal is not generic unreadable input"
    );
    assert!(
        rig.wire().is_empty(),
        "re-proof catches late modal before ANY input"
    );
    assert!(
        lock_is_free(&rig.lifecycle_lock_path()),
        "lifecycle lock released"
    );
    assert!(lock_is_free(&rig.send_lock_path()), "send lock released");
}

#[test]
fn human_prompt_after_interrupt_escape_receives_no_paste_or_enter() {
    let clear = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
    let rig = Rig::with_frame("hp-after-escape", "claude", clear);
    rig.arm_frame("onescape", HUMAN_CLAUDE);
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "must never be pasted"], &[]);
    assert_eq!(code, Some(1), "post-settle modal must refuse: {stderr}");
    Rig::human_refusal(&stderr, "Quick safety check:");
    assert!(
        stderr.contains("Escape sent, message withheld"),
        "initial cancellation must be reported truthfully: {stderr}"
    );
    assert_eq!(
        rig.transitions(),
        "onescape\n",
        "Escape changed frame, then NO later key"
    );
    assert_eq!(
        rig.wire(),
        b"\x1b",
        "only initial Escape from the clear screen was allowed"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter after interrupt settle");
    rig.abandoned_since("");
}

#[test]
fn human_prompt_blocks_bare_interrupt_without_body_or_request_transition() {
    let rig = Rig::with_frame("hp-bare", "agy", HUMAN_AGY);
    rig.seed_human_request();
    let before = rig.events();
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
    assert_eq!(code, Some(1), "bare interrupt must refuse: {stderr}");
    Rig::human_refusal(&stderr, "Do you trust");
    assert!(
        rig.wire().is_empty(),
        "bare interrupt sends no Escape into modal"
    );
    assert!(
        !rig.dir.join("messages").exists(),
        "bare cancel stores no body"
    );
    rig.abandoned_since(&before);
    assert_eq!(
        ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
        ae::requests::Status::Pending
    );
}

// Independent additive acceptance: external capture failure and actual lock ownership.
const HUMAN_CAPTURE_SHIM: &str = r#"#!/usr/bin/perl
use strict; use warnings; use Fcntl qw(:flock); use Errno qw(EAGAIN EWOULDBLOCK);
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    my $opt = $ARGV[$i++];
    if ($opt eq '-S' || $opt eq '-L' || $opt eq '-f') {
        die "setup: missing global argument" if $i == @ARGV;
        ++$i;
    } elsif ($opt ne '-u') { die "setup: unexpected global option: $opt"; }
}
my $cmd = $ARGV[$i] // die "setup: no tmux command";
sub note { open my $f, '>>', $ENV{D224_TRACE} or die "setup: trace: $!";
           print $f "$_[0]\n" or die "setup: trace write: $!";
           close $f or die "setup: trace close: $!"; }
if ($ENV{D224_MODE} eq 'lock' && ($cmd eq 'capture-pane' || $cmd eq 'send-keys')) {
    open my $f, '>>', $ENV{D224_LOCK} or die "setup: lock: $!";
    my $held = 0;
    if (!flock($f, LOCK_EX | LOCK_NB)) {
        die "setup: flock: $!" unless $! == EAGAIN || $! == EWOULDBLOCK;
        $held = 1;
    }
    note(($held ? 'held ' : 'unlocked ') . $cmd . ($cmd eq 'send-keys' ? " $ARGV[-1]" : ''));
    close $f or die "setup: lock close: $!";
}
if ($cmd eq 'capture-pane') {
    if ($ENV{D224_MODE} eq 'before' || ($ENV{D224_MODE} eq 'after' && -e $ENV{D224_ESCAPE})) {
        note('capture-failed'); exit 1;
    }
    if ($ENV{D224_MODE} eq 'key') {
        system { $ENV{D224_TMUX} } $ENV{D224_TMUX}, @ARGV;
        die "setup: real pre-key capture failed: $?" if $?;
        note('capture-confirmed'); exit 0;
    }
    note('capture-forwarded');
}
if ($cmd eq 'send-keys' && $ARGV[-1] eq 'Escape') {
    if ($ENV{D224_MODE} eq 'key') { note('escape-refused'); exit 1; }
    system { $ENV{D224_TMUX} } $ENV{D224_TMUX}, @ARGV;
    my $status = $?;
    die "setup: real Escape failed: $status" if $status;
    open my $f, '>', $ENV{D224_ESCAPE} or die "setup: escape marker: $!";
    close $f or die "setup: escape marker close: $!";
    note('escape-forwarded'); exit 0;
}

exec { $ENV{D224_TMUX} } $ENV{D224_TMUX}, @ARGV;
die "setup: real tmux exec: $!";
"#;

impl Rig {
    fn capture_fault_env(&self, mode: &str) -> Vec<(String, String)> {
        use std::os::unix::fs::PermissionsExt;
        let Some(inherited) = std::env::var_os("PATH") else {
            panic!("setup: PATH missing");
        };
        let Some(real) = std::env::split_paths(&inherited)
            .map(|dir| dir.join("tmux"))
            .find(|path| path.is_file())
        else {
            panic!("setup: real tmux executable");
        };
        let bin = self.scratch.join("fault-bin");
        assert!(
            std::fs::create_dir_all(&bin).is_ok(),
            "setup: shim directory"
        );
        assert!(
            std::fs::write(bin.join("tmux"), HUMAN_CAPTURE_SHIM).is_ok(),
            "setup: shim file"
        );
        assert!(
            std::fs::set_permissions(bin.join("tmux"), std::fs::Permissions::from_mode(0o755))
                .is_ok(),
            "setup: executable shim"
        );
        crate::warm::script(&bin.join("tmux"));
        let lock = self.send_lock_path();
        let Some(parent) = lock.parent() else {
            panic!("setup: target lock parent");
        };
        assert!(
            std::fs::create_dir_all(parent).is_ok(),
            "setup: target lock directory"
        );
        // Drop the successful guard before the unlocked observer control.
        assert!(
            ae::store::lock(&lock, Duration::ZERO).is_ok(),
            "setup: target lock inode"
        );
        [
            (
                "PATH",
                format!("{}:{}", bin.display(), inherited.to_string_lossy()),
            ),
            ("D224_TMUX", real.display().to_string()),
            ("D224_MODE", mode.to_owned()),
            (
                "D224_TRACE",
                self.scratch.join("fault.trace").display().to_string(),
            ),
            (
                "D224_ESCAPE",
                self.scratch.join("fault.escape").display().to_string(),
            ),
            ("D224_LOCK", lock.display().to_string()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    fn capture_fault_trace(&self) -> String {
        match std::fs::read_to_string(self.scratch.join("fault.trace")) {
            Ok(trace) => trace,
            Err(error) => panic!("setup: tmux shim trace must exist: {error}"),
        }
    }
}

// Same consumer test, split by process boundary to keep every helper bounded.
fn human_capture_launch_reentry(dir: std::ffi::OsString) {
    let dir = PathBuf::from(dir);
    let Some(scratch) = dir.parent().and_then(Path::parent) else {
        panic!("setup: Launch scratch parent");
    };
    let Some(session) = dir.file_name().and_then(|name| name.to_str()) else {
        panic!("setup: Launch session name");
    };
    let server = ServerId::Selected(Selector::Socket(scratch.join("sock")));
    let pane = match std::env::var("D224_LAUNCH_PANE") {
        Ok(pane) => pane,
        Err(error) => panic!("setup: Launch pane: {error}"),
    };
    let request = deliver::Request {
        dir: &dir,
        server: &server,
        pane: &pane,
        logged_target: "tui",
        target_session: session,
        pane_slot: "main",
        own_session: session,
        action: "acceptance",
        reference: "capture-launch",
        actor: "tui",
        body: "held body",
        shape: deliver::Shape::Launch,
        defer: Duration::ZERO,
        composed: Composed::NONE,
    };
    let mut err = Vec::new();
    let result = match deliver::deliver(&request, &mut err) {
        Ok(result) => result,
        Err(error) => panic!("setup: Launch delivery I/O: {error}"),
    };
    assert!(
        std::fs::write(scratch.join("launch.stderr"), &err).is_ok(),
        "setup: Launch stderr receipt"
    );
    assert!(
        matches!(
            result,
            Err(deliver::Failure::Abandoned {
                held: deliver::DeferHeld::ComposerUnreadable
            })
        ),
        "Launch capture loss must withhold: {result:?}"
    );
}

fn human_capture_launch_child(rig: &Rig, envs: &[(String, String)]) -> String {
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => panic!("setup: test executable: {error}"),
    };
    let mut child = super::cli::helper(&executable);
    child
        .args([
            "--exact",
            "deliver::human_capture_failure_consumers_withhold_application_keys",
        ])
        .envs(envs.iter().map(|(key, value)| (key, value)))
        .env("D224_LAUNCH_DIR", &rig.dir)
        .env("D224_LAUNCH_PANE", &rig.pane);
    let output = match child.output() {
        Ok(output) => output,
        Err(error) => panic!("setup: Launch child output: {error}"),
    };
    assert!(
        rig.capture_fault_trace().contains("capture-failed\n"),
        "setup: Launch capture injection did not execute"
    );
    assert!(
        output.status.success(),
        "Launch child: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "setup: Launch child did not run its one selected test"
    );
    match std::fs::read_to_string(rig.scratch.join("launch.stderr")) {
        Ok(stderr) => stderr,
        Err(error) => panic!("setup: Launch stderr receipt: {error}"),
    }
}

fn human_capture_interrupt(
    rig: &Rig,
    tool: &str,
    phase: &str,
    envs: &[(String, String)],
    before: &str,
) -> String {
    let refs: Vec<_> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let tail: &[&str] = if phase == "bare" {
        &["tui"]
    } else {
        &["tui", "held body"]
    };
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, tail, &refs);
    assert!(
        rig.capture_fault_trace().contains("capture-failed\n"),
        "setup: capture injection did not execute"
    );
    assert_eq!(code, Some(1), "{tool}/{phase}: {stderr}");
    let events = rig.events();
    let Some(delta) = events.strip_prefix(before) else {
        panic!("append-only ledger");
    };
    assert!(
        delta.contains("\"action\":\"delivery-abandoned\"")
            && delta.contains("composer unreadable")
            && !delta.contains("human-only prompt"),
        "{delta}"
    );
    assert!(!delta.contains("\"action\":\"interrupt\""), "{delta}");
    if phase == "after" {
        assert!(
            delta.contains("refused: Escape sent, message withheld (composer unreadable)"),
            "{delta}"
        );
    } else {
        assert!(
            delta.contains("refused: target stayed busy (composer unreadable)")
                && !delta.contains("Escape sent"),
            "{delta}"
        );
    }
    stderr
}

#[test]
fn human_capture_failure_consumers_withhold_application_keys() {
    // Re-entry gives the direct Launch consumer its own PATH; parent env is untouched.
    if let Some(dir) = std::env::var_os("D224_LAUNCH_DIR") {
        human_capture_launch_reentry(dir);
        return;
    }
    for (tool, clear) in [
        (
            "claude",
            include_str!("../fixtures/harness-state/claude-idle-167x40.txt"),
        ),
        (
            "agy",
            include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt"),
        ),
    ] {
        for phase in ["message", "after", "bare", "launch"] {
            let rig = Rig::with_frame(&format!("cf-{tool}-{phase}"), tool, clear);
            rig.seed_human_request();
            let before = rig.events();
            let envs = rig.capture_fault_env(if phase == "after" { "after" } else { "before" });
            let stderr = if phase == "launch" {
                human_capture_launch_child(&rig, &envs)
            } else {
                human_capture_interrupt(&rig, tool, phase, &envs, &before)
            };
            assert!(
                stderr.contains("composer unreadable: no capture"),
                "{tool}/{phase}: {stderr}"
            );
            let trace = rig.capture_fault_trace();
            assert!(
                trace.contains("capture-failed\n"),
                "setup: fault did not execute: {trace}"
            );
            let expected: &[u8] = if phase == "after" { b"\x1b" } else { b"" };
            assert_eq!(
                rig.wire(),
                expected,
                "{tool}/{phase}: no later application input"
            );
            assert_eq!(rig.enter_count(), 0);
            if phase == "after" {
                assert!(stderr.contains("Escape sent, message withheld"), "{stderr}");
                assert!(
                    trace.contains("capture-forwarded\n")
                        && trace.contains("escape-forwarded\ncapture-failed\n"),
                    "{trace}"
                );
            } else {
                assert!(
                    stderr.contains("target stayed busy (composer unreadable: no capture)")
                        && !stderr.contains("Escape sent"),
                    "{stderr}"
                );
            }
            assert_eq!(
                ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
                ae::requests::Status::Pending
            );
            assert!(lock_is_free(&rig.send_lock_path()));
            if phase == "bare" {
                assert!(!rig.dir.join("messages").exists());
            }
        }
    }
}

#[test]
fn human_bare_interrupt_holds_the_actual_target_lock_across_sessions() {
    let clear = include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt");
    for cross in [false, true] {
        let rig = Rig::with_frame(if cross { "lk-cross" } else { "lk-own" }, "agy", clear);
        let envs = rig.capture_fault_env("lock");
        let observe = || {
            let mut probe = super::cli::helper(&rig.scratch.join("fault-bin/tmux"));
            probe
                .envs(envs.iter().map(|(key, value)| (key, value)))
                .args([
                    "-u",
                    "-S",
                    rig.sock.to_str().unwrap(),
                    "capture-pane",
                    "-p",
                    "-t",
                    &rig.pane,
                ]);
            assert!(
                probe.output().unwrap().status.success(),
                "setup: real capture control"
            );
        };
        observe(); // same independent file-lock observer must first see an unlocked file
        let held = ae::store::lock(&rig.send_lock_path(), Duration::ZERO).unwrap();
        observe(); // Rust's actual lock must exclude the Perl observer
        drop(held);
        assert_eq!(
            rig.capture_fault_trace(),
            "unlocked capture-pane\ncapture-forwarded\nheld capture-pane\ncapture-forwarded\n"
        );
        std::fs::write(rig.scratch.join("fault.trace"), "").unwrap();
        let mut command = ae();
        if cross {
            let caller = "capture-caller";
            assert!(
                rig.tmux(&["new-session", "-d", "-s", caller, "exec sleep 600"])
                    .0
            );
            let pane = first_pane(
                |args| rig.tmux(args),
                &["-t", caller],
                Instant::now() + SETUP_WAIT,
            );
            let pane = pane.as_str();
            assert!(
                rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "caller"])
                    .0
            );
            assert!(
                rig.tmux(&["set-option", "-p", "-t", pane, "@ae_slot", "main"])
                    .0
            );
            let dir = rig.dir.parent().unwrap().join(caller);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("meta"), format!("session={caller}\ntmux_server_kind=socket\ntmux_server={}\nseat.main=caller\nagent_bin.main=grok\n", rig.sock.display())).unwrap();
            command
                .env("TMUX_PANE", pane)
                .arg(ae::cli::INTERRUPT)
                .arg(&dir)
                .args(["--cross-session", &format!("@{}:tui", rig.session)]);
        } else {
            command
                .env("TMUX_PANE", &rig.pane)
                .arg(ae::cli::INTERRUPT)
                .arg(&rig.dir)
                .arg("tui");
        }
        command
            .env("TMUX", format!("{},0,0", rig.sock.display()))
            .envs(envs.iter().map(|(key, value)| (key, value)));
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let trace = rig.capture_fault_trace();
        assert!(
            trace.contains("held capture-pane\n")
                && trace.contains("held send-keys cancel\n")
                && trace.contains("held send-keys Escape\n")
                && !trace.contains("unlocked"),
            "cross={cross}: {trace}"
        );
        assert_eq!(
            rig.wire(),
            b"\x1b",
            "normal bare cancel still reaches actual sink"
        );
        assert_eq!(rig.enter_count(), 0);
        assert!(!rig.dir.join("messages").exists());
        assert!(lock_is_free(&rig.send_lock_path()));
    }
}

#[test]
fn human_interrupt_failed_escape_never_claims_sent_or_pastes() {
    let clear = include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt");
    let rig = Rig::with_frame("key-fail", "agy", clear);
    rig.seed_human_request();
    let before = rig.events();
    let envs = rig.capture_fault_env("key");
    let refs: Vec<_> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "held body"], &refs);
    let trace = rig.capture_fault_trace();
    assert!(
        trace.starts_with("capture-confirmed\nescape-refused\n"),
        "setup: actual pre-read succeeds before injected Escape failure: {trace}"
    );
    assert_eq!(
        trace, "capture-confirmed\nescape-refused\n",
        "no later read after failed Escape"
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("tmux did not confirm the Escape")
            && stderr.contains("nothing was pasted")
            && !stderr.contains("Escape sent"),
        "{stderr}"
    );
    assert!(
        rig.wire().is_empty(),
        "refused Escape is never forwarded; no later paste or key"
    );
    assert_eq!(rig.enter_count(), 0);
    assert_eq!(
        rig.events(),
        before,
        "no abandoned-with-Escape or success record"
    );
    let body = stderr
        .split_once("Body preserved at ")
        .unwrap()
        .1
        .split_once(". Re-send.")
        .unwrap()
        .0;
    assert!(std::fs::read_to_string(body).unwrap().contains("held body"));
    assert_eq!(
        ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
        ae::requests::Status::Pending
    );
    assert!(lock_is_free(&rig.send_lock_path()));
}
// Independent additive acceptance: quiet capture failures and unmodelled prompt coverage.
#[test]
fn human_quiet_capture_loss_withholds_row_only_and_composer_only_targets() {
    for (tool, clear) in [
        (
            "agy",
            include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt"),
        ),
        (
            "codex",
            include_str!("../fixtures/codex-composer/codex-idle-0.155.1-200x40.esc"),
        ),
    ] {
        let rig = Rig::with_frame(&format!("qf-{tool}"), tool, clear);
        rig.seed_human_request();
        let before = rig.events();
        let mut envs = rig.capture_fault_env("before");
        envs.push(("AE_SEND_DEFER_SEC".into(), "0".into()));
        let refs: Vec<_> = envs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "withheld quiet body"], &refs);
        assert!(
            rig.capture_fault_trace().contains("capture-failed\n"),
            "setup: quiet capture fault did not execute"
        );
        assert_eq!(code, Some(1), "{tool}: {stderr}");
        assert!(
            stderr.contains("target stayed busy (composer unreadable: no capture)"),
            "{stderr}"
        );
        assert!(
            !stderr.contains("Escape sent") && !stderr.contains("human-only prompt"),
            "{stderr}"
        );
        let events = rig.events();
        let delta = events.strip_prefix(&before).expect("append-only ledger");
        assert!(
            delta.contains("\"action\":\"delivery-abandoned\"")
                && delta.contains("refused: target stayed busy (composer unreadable)"),
            "{delta}"
        );
        assert!(!delta.contains("\"action\":\"send\""), "{delta}");
        assert!(
            rig.wire().is_empty(),
            "no application input after quiet capture loss"
        );
        assert_eq!(rig.enter_count(), 0);
        assert_eq!(
            ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
            ae::requests::Status::Pending
        );
        assert!(lock_is_free(&rig.send_lock_path()));
    }
}

#[test]
fn human_uncovered_bare_interrupt_keeps_unknown_command_unmodelled() {
    let clear = include_str!("../fixtures/agy-composer/agy-composed-frame-80x24.txt");
    let rig = Rig::with_frame("hp-no-row", "not-a-tool", clear);
    let path = rig.dir.join("meta");
    let meta = std::fs::read_to_string(&path).expect("setup: meta");
    assert_eq!(
        meta.matches("agent_bin.main=not-a-tool\n").count(),
        1,
        "setup: one recorded row"
    );
    std::fs::write(
        &path,
        meta.replace("agent_bin.main=not-a-tool\n", "agent_bin.main=\n"),
    )
    .expect("setup: empty recorded binary");
    let (ok, command) = rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        &rig.pane,
        "#{pane_current_command}",
    ]);
    assert!(
        ok && command.trim().contains("perl"),
        "setup: unknown live command: {command}"
    );
    rig.seed_human_request();
    let before = rig.events();
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""));
    assert_eq!(
        rig.wire(),
        b"\x1b",
        "uncovered pane receives one explicit cancel"
    );
    assert_eq!(rig.enter_count(), 0);
    let events = rig.events();
    let delta = events.strip_prefix(&before).expect("append-only ledger");
    assert!(delta.contains("\"action\":\"interrupt\""), "{delta}");
    assert!(
        !delta.contains("delivery-abandoned") && !delta.contains("composer unreadable"),
        "{delta}"
    );
    assert!(!rig.dir.join("messages").exists());
    assert_eq!(
        ae::reply::find(&rig.dir, HUMAN_REQUEST).unwrap().status,
        ae::requests::Status::Pending
    );
    assert!(lock_is_free(&rig.send_lock_path()));
}

// ---- the oversize notice against a TUI that is busy -------------------------------

/// The pane's current text.
fn notice_screen(rig: &Rig) -> String {
    rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]).1
}

/// The oversize body the notice tests send.
fn notice_body() -> String {
    "y".repeat(9000)
}

/// How many `C-u` the TUI has received.
fn clear_count(rig: &Rig) -> usize {
    std::fs::read_to_string(format!("{}.cu", rig.enters.display()))
        .unwrap_or_default()
        .lines()
        .count()
}

/// A claude that is busy for 600 ms when the pointer arrives (a compacting
/// seat catching up on its queued input) still gets it proven and submitted:
/// the proof waits for the echo instead of giving up after a fraction of a
/// second.
#[test]
fn a_notice_to_a_tui_that_catches_up_late_is_proven_and_submitted() {
    let rig = Rig::with_mode("noticelate", "claude", 0, "stall600");
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", &notice_body()], &[]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stderr}");
    let submitted = rig.submitted();
    assert!(
        submitted
            .starts_with("⟦ae:msg from tui⟧[-] LONG BODY 9022 B in your session dir: messages/")
            && submitted.ends_with(" — read it first ⟧-⟧"),
        "{submitted}"
    );
    assert_eq!(rig.enter_count(), 1, "one Enter, after the proof");
    assert_eq!(clear_count(&rig), 0, "and no clear: nothing was wrong");
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"send\"")
            && !events.contains("[unconfirmed]")
            && !events.contains("delivery-abandoned"),
        "a plain delivered send: {events}"
    );
}

/// A pointer that cannot be proven inside the bound is NOT delivered, and the
/// journal says so: no Enter, no clear, the diagnostic action (never the
/// success one), and the operator line names what to do with a pointer that
/// may still land.
#[test]
fn a_notice_that_cannot_be_proven_in_time_is_journaled_as_not_delivered() {
    let rig = Rig::with_mode("noticestall", "claude", 0, "stall6000");
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", &notice_body()],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("Nothing was submitted"), "{stderr}");
    assert!(
        stderr.contains("the tui pane")
            && stderr.contains("may still land")
            && stderr.contains("press Enter there")
            && stderr.contains("Ctrl-U"),
        "name the seat, the leftover pointer and the next step: {stderr}"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter without the proof");
    assert_eq!(clear_count(&rig), 0, "no clear of a box ae cannot read");
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\"")
            && !events.contains("\"action\":\"send\"")
            && events.contains(
                "refused: notice not proven on screen, nothing submitted (pointer may remain staged in the pane)"
            ),
        "durable NOT delivered: {events}"
    );
}

/// A box whose content ae cannot prove, byte for byte, to be exactly its own
/// pointer is somebody's text as far as ae can tell: no Enter, no clear, no
/// restage over it. The delivery is NOT delivered, the line says the box was
/// left untouched, and the journal agrees. Each `mode` is a different way the
/// box can differ from the pointer ae pasted.
fn untouched_case(tag: &str, mode: &str, survivor: &str) {
    let rig = Rig::with_mode(tag, "claude", 0, mode);
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", &notice_body()],
        &[("AE_SEND_DEFER_SEC", "1")],
    );
    assert_eq!(code, Some(1), "{mode}: {stderr}");
    assert!(stderr.contains("Nothing was submitted"), "{mode}: {stderr}");
    assert!(stderr.contains("untouched"), "{mode}: {stderr}");
    assert!(
        stderr.contains("the tui pane")
            && stderr.contains("press Enter there")
            && stderr.contains("Ctrl-U"),
        "{mode}: name the seat and the next step: {stderr}"
    );
    assert_eq!(rig.enter_count(), 0, "{mode}: no Enter");
    assert_eq!(clear_count(&rig), 0, "{mode}: no clear, no restage");
    let screen = notice_screen(&rig);
    assert!(
        screen.contains(survivor) && screen.contains("LONG BODY"),
        "{mode}: nothing of the box was cleared: {screen}"
    );
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\"") && !events.contains("[unconfirmed]"),
        "{mode}: {events}"
    );
}

/// A human typed beside the pasted pointer while ae waited for the proof.
#[test]
fn a_failed_proof_never_clears_text_a_human_typed_beside_the_pointer() {
    untouched_case("noticehuman", "humanafter", "HUMAN-DRAFT");
}

/// A human widened one space INSIDE the pointer: every non-blank cell is still
/// ae's, which is exactly why a blank-insensitive comparison must not
/// authorise a clear.
#[test]
fn a_failed_proof_leaves_a_pointer_with_an_edited_space_untouched() {
    untouched_case("noticewsedit", "wsedit", "  LONG BODY");
}

/// A human cut the pointer short.
#[test]
fn a_failed_proof_leaves_a_partial_pointer_untouched() {
    untouched_case("noticepartial", "partial", "⟦ae:msg from tui⟧");
}

/// The wrap the strict proof cannot rejoin (a continuation row with no
/// indent): ae cannot prove the box byte for byte, so it leaves it alone
/// rather than loosening the proof into a licence to clear.
#[test]
fn a_failed_proof_leaves_a_wrap_it_cannot_rejoin_untouched() {
    untouched_case("noticewrap", "unwrapped", "LONG BODY");
}

#[test]
fn interrupt_during_the_codex_service_wait_sends_no_keys() {
    for (tag, frame) in VENDORWAIT_STYLED {
        for args in [&["tui"][..], &["tui", "hold this message"]] {
            let rig = Rig::with_frame(&format!("{tag}-int-{}", args.len()), "codex", frame);
            let (code, stderr) = rig.run(ae::cli::INTERRUPT, args, &[]);
            let reason = "target stayed busy (codex service wait)";
            assert_eq!(code, Some(1), "{tag}: {stderr}");
            assert!(stderr.contains(reason), "{tag}: {stderr}");
            assert!(rig.wire().is_empty(), "{tag}: no Escape or paste");
            assert_eq!(rig.enter_count(), 0, "{tag}: no Enter");
            let events = rig.events();
            assert!(
                events.contains("\"action\":\"delivery-abandoned\""),
                "{tag}: {events}"
            );
            assert!(events.contains(reason), "{tag}: {events}");
        }
    }
}

#[test]
fn a_codex_service_wait_after_interrupt_escape_receives_no_later_key() {
    let clear = include_str!("../fixtures/codex-composer/codex-idle-0.155.1-200x40.esc");
    let rig = Rig::with_frame("vw-after-escape", "codex", clear);
    rig.arm_frame("onescape", VENDORWAIT_STYLED[0].1);
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", "hold this message"], &[]);
    let reason = "Escape sent, message withheld (codex service wait)";
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains(reason), "{stderr}");
    assert_eq!(rig.transitions(), "onescape\n", "only the first Escape");
    assert_eq!(
        rig.wire(),
        b"\x1b",
        "no paste or key after the menu appears"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter");
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"delivery-abandoned\""),
        "{events}"
    );
    assert!(events.contains(reason), "{events}");
}

// FROZEN SPEC (vendorwait; issue #126, ae-feedback 64): a send during Codex's
// service-wait menu is refused BY NAME, and no byte reaches the menu. Append
// byte-identically to `tests/it/deliver.rs`. The styled frames are
// reconstructed from the vendor's snapshots (see `tests/it/vendorwait_spec.rs`).
const VENDORWAIT_STYLED: [(&str, &str); 3] = [
    (
        "vw-170",
        include_str!("../fixtures/codex-composer/codex-service-wait-0.170.0-80w.esc"),
    ),
    (
        "vw-152",
        include_str!("../fixtures/codex-composer/codex-service-wait-0.152.1-80w.esc"),
    ),
    (
        "vw-noretry",
        include_str!("../fixtures/codex-composer/codex-service-wait-noretry-0.170.0-80w.esc"),
    ),
];

/// RED on main (`composer occupied: 57 content cells on 3 rows`).
#[test]
fn a_send_during_the_codex_service_wait_is_refused_by_name_and_pastes_nothing() {
    for (tag, frame) in VENDORWAIT_STYLED {
        let rig = Rig::with_frame(tag, "codex", frame);
        let before = rig.events();
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", "held during the wait"],
            &[("AE_SEND_DEFER_SEC", "1")],
        );
        assert_eq!(code, Some(1), "{tag}: {stderr}");
        assert!(
            stderr
                .starts_with("ae: send to tui ABANDONED — target stayed busy (codex service wait"),
            "{tag}: the refusal names the vendor wait: {stderr}"
        );
        for wrong in [
            "composer occupied",
            "content cell",
            "human-only prompt",
            "answer it",
            "Escape sent",
        ] {
            assert!(!stderr.contains(wrong), "{tag}: {wrong:?} in {stderr}");
        }
        let events = rig.events();
        let delta = events.strip_prefix(&before).expect("append-only ledger");
        assert!(
            delta.contains("\"action\":\"delivery-abandoned\"")
                && delta.contains("target stayed busy (codex service wait"),
            "{tag}: {delta}"
        );
        assert!(!delta.contains("\"action\":\"send\""), "{tag}: {delta}");
        assert!(
            rig.wire().is_empty(),
            "{tag}: no paste and no key (Enter, Escape, digit or arrow) reached the menu"
        );
        assert_eq!(rig.enter_count(), 0, "{tag}");
        let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
        assert!(
            screen.contains("Dismiss and keep waiting"),
            "{tag}: the menu still stands: {screen}"
        );
    }
}

/// RED on main (the selected option row reads as a staged paste): the submit
/// check never reads the menu as `StillStaged`, the one verdict that sends
/// another Enter, and never claims a submission it cannot see either.
#[test]
fn submit_verification_never_reads_the_codex_service_wait_as_a_staged_paste() {
    for (tag, frame) in VENDORWAIT_STYLED {
        let rig = Rig::with_frame(&format!("{tag}-staged"), "codex", frame);
        let server = rig.server();
        assert!(
            deliver::input_busy(&server, &rig.pane, InputModel::StyleDelimited),
            "{tag}: the menu is never safe to paste into"
        );
        let verdict = deliver::still_staged(&server, &rig.pane, InputModel::StyleDelimited);
        assert!(
            matches!(verdict, deliver::SubmitState::Unknown(_)),
            "{tag}: {verdict:?}"
        );
        assert!(rig.wire().is_empty(), "{tag}: reading sends nothing");
    }
}

/// codex-cli 0.174.0 draws its composer between two rules with no blank row
/// below it, and a footer that wraps under the lower one
/// (tests/fixtures/codex-composer/README.md). The whole send reaches such an
/// idle seat and reads its submit from the emptied box; an unsent draft in the
/// same box still holds it, by the draft's own cells.
#[test]
fn a_send_lands_in_an_idle_ruled_codex_box_and_a_draft_in_it_still_holds() {
    let idle = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    let working = include_str!("../fixtures/codex-composer/codex-working-0.174.0-80x30.esc");
    let draft = include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
    let now = [("AE_SEND_DEFER_SEC", "0")];
    let rig = Rig::with_frame("cx174-send", "codex", idle);
    rig.arm_frame("onenter", working);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "into the ruled box"], &now);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(rig.transitions(), "onenter\n", "one Enter, no key after it");
    assert_eq!(rig.enter_count(), 1);
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    assert!(wire.contains("into the ruled box"), "{wire:?}");

    let rig = Rig::with_frame("cx174-draft", "codex", draft);
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", "held by the draft"], &now);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("target stayed busy (composer occupied: 9 content cells on 1 row)"),
        "{stderr}"
    );
    assert!(rig.wire().is_empty(), "nothing reaches the draft");
    assert_eq!(rig.enter_count(), 0);
}

/// Composite of the measured 0.174.0 styled ruled frames and the Voice layout
/// at upstream tag `rust-v0.174.0` (`composer_layout.rs`, `voice_strip.rs` and the
/// `voice_composer` snapshot). Voice draws status, optionally its meters, and a
/// blank before the textarea. The same lower rule and footer follow the input.
fn codex_voice(frame: &str, status: &str, with_meters: bool) -> String {
    let prompt = frame
        .find("\x1b[1m\x1b[39m›")
        .unwrap_or_else(|| panic!("measured prompt missing from Codex fixture"));
    let meters = if with_meters {
        "  \x1b[2mmic \x1b[0;36m▁▂▁▁▃▁\x1b[0;2m  codex \x1b[0;35m▁▁▂▁▁▃\x1b[0m\n"
    } else {
        ""
    };
    format!(
        "{}{status}\n{meters}\n{}",
        &frame[..prompt],
        &frame[prompt..]
    )
}

const VOICE_LISTENING: &str = " \x1b[2mvoice \x1b[0;1;31m●\x1b[0m listening                                     \x1b[2m/voice mute   /voice stop\x1b[0m";

#[test]
fn a_send_reaches_the_empty_codex_voice_composer_once() {
    let idle = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    let working = include_str!("../fixtures/codex-composer/codex-working-0.174.0-80x30.esc");
    let narrow = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-30x30.esc");
    let key_hint = " \x1b[2mvoice \x1b[0;1;31m●\x1b[0m listening                                       \x1b[1mf9\x1b[0;2m mute     /voice stop\x1b[0m";
    let muted = " \x1b[2mvoice \x1b[0;90m◌\x1b[0m muted                                           \x1b[1mf9\x1b[0;2m unmute   /voice stop\x1b[0m";
    let connecting = " \x1b[2mvoice \x1b[0;36m⠋\x1b[0m connecting                                                 \x1b[2m/voice stop\x1b[0m";
    let compact = " \x1b[2mvoice            /voice stop\x1b[0m";
    let body = "send while Voice stays on";
    for (tag, before, after, status, meters) in [
        ("cxvoice-meter", idle, working, VOICE_LISTENING, true),
        ("cxvoice-keyhint", idle, working, key_hint, true),
        ("cxvoice-muted", idle, working, muted, false),
        ("cxvoice-connecting", idle, working, connecting, true),
        ("cxvoice-narrow", narrow, narrow, compact, false),
    ] {
        let rig = Rig::with_frame(tag, "codex", &codex_voice(before, status, meters));
        rig.arm_frame("onenter", &codex_voice(after, status, meters));
        let (code, stderr) = rig.run(ae::cli::SEND, &["tui", body], &[("AE_SEND_DEFER_SEC", "0")]);
        assert_eq!(code, Some(0), "{tag}: {stderr}");
        assert_eq!(rig.transitions(), "onenter\n");
        assert_eq!(rig.enter_count(), 1);
        let bytes = rig.wire();
        let wire = String::from_utf8_lossy(&bytes);
        assert_eq!(wire.matches(body).count(), 1, "{tag}: {wire:?}");
        assert!(!wire.contains('\u{15}'), "{tag}: no draft-clearing key");
    }
}

#[test]
fn a_real_draft_in_the_codex_voice_composer_blocks_every_key() {
    let draft = include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
    let rig = Rig::with_frame(
        "cxvoice-draft",
        "codex",
        &codex_voice(draft, VOICE_LISTENING, true),
    );
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "leave the voice draft alone"],
        &[("AE_SEND_DEFER_SEC", "0")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("composer occupied: 9 content cells on 1 row"),
        "{stderr}"
    );
    assert!(rig.wire().is_empty(), "the target draft receives no input");
    assert_eq!(rig.enter_count(), 0);
}

#[test]
fn a_restored_image_above_the_codex_prompt_blocks_delivery() {
    let idle = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    // At `rust-v0.174.0`, `composer_layout.rs` places a restored remote image
    // and a blank above the textarea. `attachment_state.rs` draws its cyan
    // label at the two-column textarea inset even when the prompt has no text.
    let prompt = "\x1b[1m\x1b[39m›";
    let (above, below) = idle
        .split_once(prompt)
        .unwrap_or_else(|| panic!("measured prompt missing from Codex fixture"));
    let frame = format!("{above}  \x1b[36m[Image #1]\x1b[0m\n\n{prompt}{below}");
    let rig = Rig::with_frame("cxrestoredimage", "codex", &frame);
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "leave the pending image draft alone"],
        &[("AE_SEND_DEFER_SEC", "0")],
    );
    assert!(
        rig.wire().is_empty(),
        "the image draft received input: {stderr}"
    );
    assert_eq!(rig.enter_count(), 0);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("composer occupied"), "{stderr}");
}

/// The animated strip in the upstream `voice_controls_follow_configured_mute_binding_and_unbinding`
/// snapshot has three spaces before `mic` at both v0.174.0 and v0.175.0. The
/// renderer's one-column inset adds to the two spaces in the meter label.
/// Keep the old frames above as controls and pair this strip with measured boxes.
const ANIMATED_VOICE_METER: &str =
    "   \x1b[2mmic \x1b[0;36m▆▅▄▃▂▁\x1b[0;2m  codex \x1b[0;35m▁▃▄▅▆█\x1b[0m";

fn codex_animated_voice(frame: &str, meter: &str, restored_images: &str) -> String {
    let prompt = "\x1b[1m\x1b[39m›";
    let (above, textarea) = frame
        .split_once(prompt)
        .unwrap_or_else(|| panic!("measured prompt missing from Codex fixture"));
    format!("{above}{VOICE_LISTENING}\n{meter}\n\n{restored_images}{prompt}{textarea}")
}

#[test]
fn animated_voice_delivers_to_an_empty_codex_box_once() {
    let idle = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    let working = include_str!("../fixtures/codex-composer/codex-working-0.174.0-80x30.esc");
    let body = "send into the animated voice composer";
    for (tag, meter) in [
        ("cx175-voice", ANIMATED_VOICE_METER),
        // A vendor label change within the same chrome row leaves the textarea idle.
        (
            "cx175-relabeled",
            "   \x1b[2minput \x1b[0;36m▆▅▄▃▂▁\x1b[0;2m  output \x1b[0;35m▁▃▄▅▆█\x1b[0m",
        ),
    ] {
        let rig = Rig::with_frame(tag, "codex", &codex_animated_voice(idle, meter, ""));
        rig.arm_frame("onenter", &codex_animated_voice(working, meter, ""));
        let (code, stdout, stderr) =
            rig.run_said(ae::cli::SEND, &["tui", body], &[("AE_SEND_DEFER_SEC", "0")]);
        assert_eq!(code, Some(0), "{tag}: {stderr}");
        assert!(stdout.contains("outcome: sent"), "{tag}: {stdout}");
        let bytes = rig.wire();
        let wire = String::from_utf8_lossy(&bytes);
        assert_eq!(wire.matches(body).count(), 1, "{tag}: {wire:?}");
        assert!(!wire.contains('\u{15}'), "{tag}: no draft-clearing key");
        assert_eq!(rig.enter_count(), 1, "{tag}");
        assert_eq!(rig.transitions(), "onenter\n", "{tag}");
    }
}

#[test]
fn animated_voice_preserves_a_typed_or_wrapped_codex_draft() {
    let short = include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
    let wrapped = include_str!("../fixtures/codex-composer/codex-typed-wrapped-0.174.0-80x30.esc");
    // A leading newline puts the whole measured wrap below an empty prompt row:
    // the first line of the textarea can be empty while subsequent lines hold a draft.
    let wrapped = wrapped.replacen("\x1b[1m\x1b[39m›", "\x1b[1m\x1b[39m›\x1b[0m\n ", 1);
    let wrapped_text = "please review the composer detector in the delivery path and report every \
                        row it counts as content, including the footer rows below the box, before \
                        you change anything in the parser or its fixtures so that the cause is shown \
                        on a recorded frame first";
    let rejected = "leave the voice draft alone";
    for (tag, frame, draft, rows) in [
        ("cx175-typed", short, "fix the bug", "1 row"),
        ("cx175-wrapped", wrapped.as_str(), wrapped_text, "4 rows"),
    ] {
        let rig = Rig::with_frame(
            tag,
            "codex",
            &codex_animated_voice(frame, ANIMATED_VOICE_METER, ""),
        );
        let before = rig.events();
        let (code, stderr) = rig.run(
            ae::cli::SEND,
            &["tui", rejected],
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        let cells = draft.chars().filter(|ch| !ch.is_whitespace()).count();
        let precise = format!("composer occupied: {cells} content cells on {rows}");
        assert_eq!(code, Some(1), "{tag}: {stderr}");
        assert!(stderr.contains(&precise), "{tag}: {stderr}");
        assert!(!stderr.contains(draft), "{tag}: {stderr}");
        let events = rig.events();
        let delta = events.strip_prefix(&before).expect("append-only ledger");
        assert!(
            delta.contains("\"action\":\"delivery-abandoned\"") && delta.contains(rejected),
            "{tag}: {delta}"
        );
        assert!(!delta.contains("\"action\":\"send\""), "{tag}: {delta}");
        assert!(rig.wire().is_empty(), "{tag}: the draft received input");
        assert_eq!(rig.enter_count(), 0, "{tag}");
    }
}

#[test]
fn animated_voice_does_not_hide_a_restored_image_above_the_codex_prompt() {
    let idle = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    // The upstream layout places restored remote image labels after the
    // voice separator and before a second blank above the textarea.
    let frame = codex_animated_voice(
        idle,
        ANIMATED_VOICE_METER,
        "  \x1b[36m[Image #1]\x1b[0m\n\n",
    );
    let rig = Rig::with_frame("cx175-image", "codex", &frame);
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "leave the restored voice image alone"],
        &[("AE_SEND_DEFER_SEC", "0")],
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("composer occupied"), "{stderr}");
    assert!(rig.wire().is_empty(), "the attachment draft received input");
    assert_eq!(rig.enter_count(), 0);
}
