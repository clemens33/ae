//! Frozen acceptance tests for slice `leadsolo` (colead optional, off by default).

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures own private configs, tools, scratch state and tmux servers"
)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ae::config::{parse_identity, workspace_key_in};
use ae::entry::{DEFAULT_CONFIG, HELP};
use ae::events::{Event, RoutingMember};
use ae::install::sha256_hex;
use ae::meta::{Meta, instructions_owed, read_bytes};
use ae::render::context_document;
use ae::session_launch::is_bound_resume;
use ae::telegram::routing::{
    Chosen, Inbound, Route, RunningSession, Seat as TgSeat, Sticky, decide,
};

use super::app_writer_spec::Rig as WriterRig;
use super::cli::{OwnedScratch, ae};
use super::deliver::wait_fake_drawn;
use super::phase2::{run_tmux, tmux_present};
use super::relay_chat_spec::Rig as RelayRig;
use super::support::{PANE_WAIT, observe};

const RULE_11_PIN: &str = r"(11) Cross-provider review: when doctrine requires a second read of a gated diff or a significant plan, research, design or debugging decision, the reviewer must use a different model provider from the producer. Verdicts need no review. Fixes go to the same reviewer. Reviewers never edit the subject. A BLOCKER names the input or state, wrong result and command or test that would fail. Without all three, mark the finding unproven. It cannot block alone. Class by served model, not harness: Anthropic = claude*; OpenAI = codex*; xAI = grok*; Google = agy. Other or mutable profiles, esp. opencode, must name the active upstream provider/model. Same-provider reviews add depth but cannot gate, nor can /ultrareview or same-model security skills. Rank by provider, fit, then cost. xAI counts when quota allows and should periodically break the Anthropic/OpenAI dyad. Peers gate only across providers, whoever spawned whom. Log provider/profile in verdicts, e.g. gate: <provider>/<profile> PASS. If none qualify, report it. The gate stays open and nothing may be committed unless the human explicitly invokes the existing no-review fallback.";

const PEER_ROLE_PIN: &str = r" LEADERSHIP PEER: you are one of two EQUAL leads. Lead and colead are interchangeable. The main slot anchors lifecycle only. Both peers interface with the human, triage, decide, delegate, gate and review. Assign one owner per decision. Whoever opens the topic proposes its owner. The other peer challenges once with concrete evidence and records dissent in memo. The owner then decides and both commit to that ruling. Escalate to the human only when ownership itself is unclear or disputed, or when safety or irreversibility warrants it. Run second reads on each other's gated diffs and hunt the blind spots in each other's reasoning. Delegate execution by default under rule 9 (implementation, tests, docs, chores, research, scoping and evidence). Each peer owns its workers. Never retire the other peer's worker without an explicit handoff.";

const CLAUDE_FAKE_SCRIPT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
if (@ARGV && $ARGV[0] eq '--version') { print "claude 2.1.332\n"; exit 0; }
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
my $tag = $ENV{AE_FAKE_TAG} // "default";
my $dir = "__STATE__";
my $bar = "\xe2\x94\x80" x 60;
my $caret = "\xe2\x9d\xaf";
my $brain = "\xf0\x9f\xa7\xa0";
my $chev = "\xe2\x8f\xb5";
my $spin = "\xe2\x9c\xb3";
my $done = "\xe2\x9c\xbb";
my $ellipsis = "\xe2\x80\xa6";
my $dot = "\xc2\xb7";
my $down = "\xe2\x86\x93";
sub state_now {
    my $b = (-e "$dir/$tag.busy") ? 1 : 0;
    my $d = (-e "$dir/$tag.draft") ? 1 : 0;
    my $t = (-e "$dir/$tag.trust") ? 1 : 0;
    my $s = (-e "$dir/$tag.shell") ? "s" : "";
    return "$b$d$t$s";
}
sub draw {
    my $code = shift;
    my ($b, $d, $t, $s) = split(//, $code);
    print "\e[H\e[2J\e[?2004h";
    if ($t) {
        print "Do you trust the contents of this project?\r\n";
        print "$caret Yes, I trust this folder\r\n";
        print "  No, exit\r\n";
        print "Enter to confirm $dot Esc to cancel\r\n";
    } else {
        if ($b) {
            print "$spin Thinking$ellipsis (3s $dot esc to interrupt)\r\n";
        } elsif ($s) {
            print "$done Fake $dot done (0s) $dot 1 shell still running\r\n";
        } else {
            print "$done Fake $dot done (0s)\r\n";
        }
        print "$bar\r\n";
        print $d ? "\e[1m$caret\e[0m\xc2\xa0half a sentence\r\n" : "\e[1m$caret\e[0m\xc2\xa0\r\n";
        print "$bar\r\n";
        print "  $brain Opus 5.5 (high)  fake\r\n";
        # The colours are the vendor's (shellmark/shell1-fullscreen-2.1.357-80x24.esc).
        print $s
            ? "  \e[38;5;211m$chev$chev bypass permissions on\e[38;5;248m $dot \e[38;5;44m1 shell\e[38;5;248m $dot $down to manage\e[39m\r\n"
            : "  $chev$chev bypass permissions on\r\n";
    }
    open(my $fh, '>', "$dir/$tag.drawn") or die;
    print $fh "$code\n";
    close($fh);
}
my $shown = state_now();
draw($shown);
while (1) {
    my $now = state_now();
    if ($now ne $shown) { draw($now); $shown = $now; }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        my $chunk = '';
        my $n = sysread(STDIN, $chunk, 4096);
        last if !defined($n) || $n == 0;
    }
}
"#;

/// The cell of the vendor's mode row while one background shell runs.
const SHELL_CELL: &str = " · 1 shell · ↓ to manage";

/// A pass-through `tmux` that starts the colead's background shell on the first
/// call made while the launch holds the session's lifecycle lock. The drop asks
/// its first check before that lock and its second one under it, so the shell
/// starts between the two. The call goes on only once the pane shows the shell.
const SHELL_UNDER_LOCK_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Fcntl qw(:flock);
my $tmux = "__TMUX__";
my $receipt = "__FRAMES__/shell-under-lock";
if (!-e $receipt && open(my $lock, '+<', "__LOCK__")) {
    if (!flock($lock, LOCK_EX | LOCK_NB)) {
        open(my $shell, '>', "__FRAMES__/colead.shell") or die "start the shell: $!";
        close($shell) or die "start the shell: $!";
        my $shown = 0;
        for (1 .. 1200) {
            my $screen = `'$tmux' -u -S '__SOCK__' capture-pane -p -t '__PANE__'`;
            if ($screen =~ /__CELL__/) { $shown = 1; last; }
            select(undef, undef, undef, 0.025);
        }
        die "the pane never showed the shell" if !$shown;
        open(my $seen, '>', $receipt) or die "receipt: $!";
        close($seen) or die "receipt: $!";
    }
    close($lock);
}
exec {$tmux} $tmux, @ARGV;
die "exec tmux: $!";
"#;

const OPENCODE_FAKE_SCRIPT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
if (@ARGV && $ARGV[0] eq '--version') { print "opencode 1.0.0\n"; exit 0; }
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[H\e[2Jopencode unread\r\n";
while (1) {
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        my $chunk = '';
        my $n = sysread(STDIN, $chunk, 4096);
        last if !defined($n) || $n == 0;
    }
}
"#;

const CODEX_FAKE_SCRIPT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
if (@ARGV && $ARGV[0] eq '--version') { print "codex 0.178.0\n"; exit 0; }
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
if ($ENV{AE_HOME}) {
    if (opendir(my $sessions, "$ENV{AE_HOME}/sessions")) {
        for my $name (readdir($sessions)) {
            next if $name =~ /^\./;
            my $sid = "$ENV{AE_HOME}/sessions/$name/codex.worker.0.sid";
            if (open(my $file, '>', $sid)) { print $file "0199c0de-1234-4890-abcd-ef0123456789\n"; close($file); }
        }
        closedir($sessions);
    }
}
print "\e[?2004h\e[H\e[2J";
print "\e[1m\xe2\x80\xba\e[0m\xc2\xa0\r\n\r\n  gpt-6.2-sol high  ~/x\r\n";
while (1) {
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        my $chunk = '';
        my $n = sysread(STDIN, $chunk, 4096);
        last if !defined($n) || $n == 0;
    }
}
"#;

const SPAWN_CLAUDE_SCRIPT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
if (@ARGV && $ARGV[0] eq '--version') { print "claude 2.1.332\n"; exit 0; }
my $out = "__STATE__/sp.received";
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
my $border = "\xe2\x94\x80" x 400;
my $ornament = "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
sub draw {
    my ($content) = @_;
    $content =~ s/[\r\n]/ /g;
    print "\e[H\e[2Jfake claude transcript\r\n";
    print "\e[1m$ornament\e[0m$nbsp$content\r\n$border\r\n  fake-model  ~/x\r\n";
}
draw("");
my ($buf, $pasting, $ch) = ("", 0, "");
while (1) {
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, $ch, 1);
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; next; }
    if ($buf =~ s/\e\[201~\z//) { $pasting = 0; draw($buf); next; }
    if ($pasting && $ch eq "\r") { chop($buf); $buf .= "\n"; next; }
    if (!$pasting && ($ch eq "\r" || $ch eq "\n")) {
        $buf =~ s/[\r\n]\z//;
        open(my $fh, '>>', $out) or die;
        binmode($fh);
        print $fh $buf;
        close($fh);
        $buf = "";
        draw("");
        next;
    }
    draw($buf) unless $pasting;
}
"#;

struct InitRig {
    scratch: OwnedScratch,
    config: PathBuf,
    bin: PathBuf,
}

impl InitRig {
    fn new(tag: &str, tools: &[&str]) -> Self {
        let mut scratch = OwnedScratch::root("leadsolo-init", tag);
        scratch.add_tmux_server(scratch.join("tmux.sock"));
        let config = scratch.join("selected").join("config");
        let bin = scratch.join("bin");
        std::fs::create_dir_all(&bin).expect("fake bin");
        super::cli::keep_pane_path(&scratch.join("home"));
        for tool in tools {
            let path = bin.join(tool);
            std::fs::write(&path, b"not executed\n").expect("fake tool");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("executable fake");
        }
        Self {
            scratch,
            config,
            bin,
        }
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = ae()
            .env("HOME", self.scratch.join("home"))
            .env("AE_HOME", self.scratch.join("state"))
            .env("CONFIG_FILE", &self.config)
            .env("PATH", &self.bin)
            .env(super::cli::PANE_PATH, &self.bin)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SESSION")
            .args(args)
            .output()
            .expect("ae init runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn try_tmux(&self, tail: &[&str]) -> (bool, String) {
        let sock = self.scratch.join("tmux.sock").display().to_string();
        let mut args = vec![
            "-f".to_owned(),
            "/dev/null".to_owned(),
            "-S".to_owned(),
            sock,
        ];
        args.extend(tail.iter().map(|word| (*word).to_owned()));
        run_tmux(&args, self.scratch.path())
    }

    fn tmux(&self, tail: &[&str]) -> String {
        let (ok, out) = self.try_tmux(tail);
        assert!(ok, "init tmux {tail:?}: {out}");
        out
    }

    fn start_ui(&self, tail: &[&str]) {
        assert!(tmux_present(&self.scratch), "init UI requires tmux");
        let home = self.scratch.join("home").display().to_string();
        let state = self.scratch.join("state").display().to_string();
        let config = self.config.display().to_string();
        let path = self.bin.display().to_string();
        let mut args = vec![
            "start-server",
            ";",
            "set-option",
            "-g",
            "remain-on-exit",
            "on",
            ";",
            "new-session",
            "-d",
            "-s",
            "ui",
            "-x",
            "180",
            "-y",
            "60",
            "/usr/bin/env",
            "-u",
            "TMUX",
            "-u",
            "TMUX_PANE",
            "-u",
            "AE_SESSION",
        ];
        let envs = [
            "AE_TEST_NO_ALT=1".to_owned(),
            format!("HOME={home}"),
            format!("AE_HOME={state}"),
            format!("CONFIG_FILE={config}"),
            format!("PATH={path}"),
            format!("{}={path}", super::cli::PANE_PATH),
        ];
        for e in &envs {
            args.push(e);
        }
        let mut full: Vec<&str> = args;
        full.push(env!("CARGO_BIN_EXE_ae"));
        full.push("init");
        full.extend_from_slice(tail);
        self.tmux(&full);
    }

    fn wait_screen(&self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut last = String::new();
        loop {
            let (ok, out) =
                self.try_tmux(&["capture-pane", "-p", "-J", "-t", "ui:0.0", "-S", "-200"]);
            if ok {
                if out.contains(needle) {
                    return out;
                }
                last = out;
            }
            assert!(
                Instant::now() < deadline,
                "waiting for {needle:?}; last capture:\n{last}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn answer(&self, prompt: &str, value: &str) -> String {
        let out = self.wait_screen(prompt);
        if !value.is_empty() {
            self.tmux(&["send-keys", "-l", "-t", "ui:0.0", value]);
        }
        self.tmux(&["send-keys", "-t", "ui:0.0", "Enter"]);
        out
    }
}

struct SessRig {
    scratch: OwnedScratch,
    home: PathBuf,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    bin: PathBuf,
    sock: PathBuf,
    frames: PathBuf,
}

impl SessRig {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("leadsolo", tag);
        let sock = scratch.join("tmux.sock");
        scratch.add_tmux_server(sock.clone());
        let home = scratch.join("home");
        let state = scratch.join("state");
        let config = home.join(".ae").join("config");
        let project = scratch.join("project");
        let bin = scratch.join("bin");
        let frames = scratch.join("frames");
        for dir in [&home, &state, &project, &bin, &frames] {
            std::fs::create_dir_all(dir).expect("rig dir");
        }
        std::fs::create_dir_all(home.join(".ae")).expect("ae dir");
        assert!(tmux_present(&scratch), "leadsolo integration requires tmux");
        Self {
            scratch,
            home,
            state,
            config,
            project,
            bin,
            sock,
            frames,
        }
    }

    fn install_fakes(&self) -> (String, String, String) {
        let perl =
            ae::doctor::resolve_on_path("perl").unwrap_or_else(|| PathBuf::from("/usr/bin/perl"));
        let mut paths = Vec::new();
        for (name, script_body) in [
            ("claude", CLAUDE_FAKE_SCRIPT),
            ("opencode", OPENCODE_FAKE_SCRIPT),
            ("codex", CODEX_FAKE_SCRIPT),
        ] {
            let bin = self.bin.join(name);
            std::fs::copy(&perl, &bin).expect("copy perl");
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
                .expect("executable fake");
            super::warm::perl(&bin);
            let script = self.scratch.join(format!("{name}.pl"));
            let body = script_body.replace("__STATE__", &self.frames.display().to_string());
            std::fs::write(&script, body).expect("write fake script");
            paths.push(format!("{} {}", bin.display(), script.display()));
        }
        let sp_script = self.scratch.join("spawn-claude.pl");
        let sp_body = SPAWN_CLAUDE_SCRIPT.replace("__STATE__", &self.frames.display().to_string());
        std::fs::write(&sp_script, sp_body).expect("write spawn fake");
        (paths.remove(0), paths.remove(0), paths.remove(0))
    }

    /// Put a `claude` on the PATH of the panes that takes any option and stays, for a
    /// profile that names no script. The copy of perl ends at the first option it does not know.
    fn install_claude(&self) {
        self.install_fakes();
        super::cli::keep_pane_path(&self.home);
        let bin = self.bin.join("claude");
        std::fs::rename(self.scratch.join("claude.pl"), &bin).expect("the script is claude");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
            .expect("executable claude");
        super::warm::script(&bin);
    }

    fn spawn_claude_cmd(&self) -> String {
        format!(
            "{} {}",
            self.bin.join("claude").display(),
            self.scratch.join("spawn-claude.pl").display()
        )
    }

    fn command(&self, args: &[&str]) -> super::cli::Runner {
        let sys_path = std::env::var("PATH").unwrap_or_default();
        let mut cmd = ae();
        cmd.current_dir(&self.project)
            .env("HOME", &self.home)
            .env("AE_HOME", &self.state)
            .env("CONFIG_FILE", &self.config)
            .env("PATH", format!("{}:{sys_path}", self.bin.display()))
            .env(
                super::cli::PANE_PATH,
                format!("{}:{sys_path}", self.bin.display()),
            )
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &self.sock)
            .env("AE_NO_AUTOSTART", "1")
            .env("AE_TEST_GO_USAGE_URL", "http://127.0.0.1:9/")
            .env("AE_TEST_COPILOT_USAGE_URL", "http://127.0.0.1:9/")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SESSION")
            .args(args);
        cmd
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = self.command(args).output().expect("run ae");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn run_with_caller_env(
        &self,
        args: &[&str],
        tmux: Option<&str>,
        pane: Option<&str>,
        ae_session: Option<&str>,
    ) -> (Option<i32>, String, String) {
        let mut cmd = self.command(args);
        if let Some(val) = tmux {
            cmd.env("TMUX", val);
        }
        if let Some(val) = pane {
            cmd.env("TMUX_PANE", val);
        }
        if let Some(val) = ae_session {
            cmd.env("AE_SESSION", val);
        }
        let out = cmd.output().expect("run ae");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let mut args = vec![
            "-f".to_owned(),
            "/dev/null".to_owned(),
            "-S".to_owned(),
            self.sock.display().to_string(),
        ];
        args.extend(tail.iter().map(|word| (*word).to_owned()));
        run_tmux(&args, self.scratch.path())
    }

    fn dir(&self, session: &str) -> PathBuf {
        self.state.join("sessions").join(session)
    }

    fn meta(&self, session: &str) -> String {
        std::fs::read_to_string(self.dir(session).join("meta")).expect("session meta")
    }

    fn events_raw(&self, session: &str) -> String {
        std::fs::read_to_string(self.dir(session).join("events.jsonl")).unwrap_or_default()
    }

    fn events(&self, session: &str) -> Vec<Event> {
        self.events_raw(session)
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .collect()
    }

    fn panes(&self, session: &str) -> Vec<(String, String, String, String)> {
        let (ok, out) = self.tmux(&[
            "list-panes",
            "-s",
            "-t",
            &format!("={session}"),
            "-F",
            "#{pane_id}|#{@ae_slot}|#{@ae_agent}|#{pane_pid}",
        ]);
        if !ok {
            return Vec::new();
        }
        out.lines()
            .filter_map(|line| {
                let mut parts = line.splitn(4, '|');
                Some((
                    parts.next()?.to_owned(),
                    parts.next()?.to_owned(),
                    parts.next()?.to_owned(),
                    parts.next()?.to_owned(),
                ))
            })
            .collect()
    }

    fn slot_pane(&self, session: &str, slot: &str) -> String {
        self.panes(session)
            .into_iter()
            .find(|(_, s, _, _)| s == slot)
            .unwrap_or_else(|| panic!("missing slot {slot} in {session}"))
            .0
    }

    fn pane_alive(&self, pane_id: &str) -> bool {
        let (ok, out) = self.tmux(&[
            "display-message",
            "-p",
            "-t",
            pane_id,
            "#{pane_dead}|#{pane_pid}",
        ]);
        ok && out.trim().starts_with("0|")
    }

    fn wait_drawn(&self, tag: &str, expected: &str) {
        let marker = self.frames.join(format!("{tag}.drawn"));
        let deadline = Instant::now() + PANE_WAIT;
        while Instant::now() < deadline {
            if let Ok(got) = std::fs::read_to_string(&marker)
                && got.trim() == expected
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timeout waiting for frame {tag}={expected}");
    }

    fn set_colead_frame(&self, busy: bool, draft: bool, trust: bool) {
        let flag = |name: &str, on: bool| {
            let path = self.frames.join(format!("colead.{name}"));
            if on {
                std::fs::write(path, b"1").expect("set frame flag");
            } else {
                let _ = std::fs::remove_file(path);
            }
        };
        flag("busy", busy);
        flag("draft", draft);
        flag("trust", trust);
        let code = format!("{}{}{}", u8::from(busy), u8::from(draft), u8::from(trust));
        self.wait_drawn("colead", &code);
    }

    /// A pair whose colead declared `done` and shows an empty box, in a window
    /// wide enough for the vendor's whole mode row.
    fn plant_finished_pair(&self, session: &str) -> String {
        let pane = self.plant_pair(session);
        let (ok, out) = self.tmux(&["resize-window", "-t", &pane, "-x", "200", "-y", "50"]);
        assert!(ok, "{out}");
        // Drawn again at the new width.
        self.set_colead_frame(true, false, false);
        self.set_colead_frame(false, false, false);
        self.declare_as(session, &pane, &["done", "finished"]);
        pane
    }

    /// Start the colead's background shell and wait until its pane shows it.
    fn start_colead_shell(&self, pane: &str) {
        std::fs::write(self.frames.join("colead.shell"), b"1").expect("set shell flag");
        self.wait_drawn("colead", "000s");
        let deadline = Instant::now() + PANE_WAIT;
        loop {
            let (_, screen) = self.tmux(&["capture-pane", "-p", "-t", pane]);
            if screen.contains(SHELL_CELL) {
                return;
            }
            assert!(Instant::now() < deadline, "no shell cell:\n{screen}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Put [`SHELL_UNDER_LOCK_TMUX`] first on the launch's PATH. Returns the
    /// receipt it leaves once the shell started under the lifecycle lock.
    fn start_shell_under_lock(&self, session: &str, pane: &str) -> PathBuf {
        let real = ae::doctor::resolve_on_path("tmux").expect("real tmux");
        let lock = self
            .state
            .join("sessions")
            .join(format!(".lifecycle.{session}.lock"));
        let wrapper = self.bin.join("tmux");
        let body = SHELL_UNDER_LOCK_TMUX
            .replace("__TMUX__", &real.display().to_string())
            .replace("__FRAMES__", &self.frames.display().to_string())
            .replace("__LOCK__", &lock.display().to_string())
            .replace("__SOCK__", &self.sock.display().to_string())
            .replace("__PANE__", pane)
            .replace("__CELL__", SHELL_CELL);
        std::fs::write(&wrapper, body).expect("write tmux wrapper");
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
            .expect("executable wrapper");
        super::warm::script(&wrapper);
        self.frames.join("shell-under-lock")
    }

    fn plant_pair(&self, session: &str) -> String {
        let (claude_cmd, _, _) = self.install_fakes();
        let sp_cmd = self.spawn_claude_cmd();
        std::fs::write(
            &self.config,
            format!(
                "[profiles]\nlead_p = \"AE_FAKE_TAG=lead {claude_cmd}\"\n\
                 colead_p = \"AE_FAKE_TAG=colead {claude_cmd}\"\nsp = \"{sp_cmd}\"\n\
                 [roster]\nlead = lead_p\ncolead = colead_p\n\
                 [workspace]\nmain = lead\nworkers = colead\n\
                 layout = lead-pair\nwatchdog = false\nchat = off\n"
            ),
        )
        .expect("pair config");
        let (code, out, err) = self.run(&["--local", session, "--no-attach"]);
        assert_eq!(code, Some(0), "{out}\n{err}");
        self.wait_drawn("lead", "000");
        self.wait_drawn("colead", "000");
        self.slot_pane(session, "worker.0")
    }

    fn declare_as(&self, session: &str, pane: &str, args: &[&str]) {
        let tmux = format!("{},1,0", self.sock.display());
        let target = format!("@{session}");
        let mut full = vec![target.as_str(), "state"];
        full.extend_from_slice(args);
        let (code, out, err) =
            self.run_with_caller_env(&full, Some(&tmux), Some(pane), Some(session));
        assert_eq!(code, Some(0), "{full:?}: {out}\n{err}");
    }

    fn attach_client(&self, session: &str, viewer: &str) -> String {
        let attach = format!(
            "exec env -u TMUX -u AE_SESSION tmux -S {} attach -t ={session}",
            self.sock.display()
        );
        assert!(
            self.tmux(&[
                "new-session",
                "-d",
                "-s",
                viewer,
                "-x",
                "200",
                "-y",
                "50",
                &attach
            ])
            .0
        );
        let deadline = Instant::now() + PANE_WAIT;
        while Instant::now() < deadline {
            let (_, listed) = self.tmux(&["list-clients", "-F", "#{client_session}"]);
            if listed.lines().any(|s| s.trim() == session) {
                return format!("={viewer}:0.0");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("no client attached to {session}");
    }
}

fn solo_launch_config(rig: &SessRig) {
    std::fs::write(
        &rig.config,
        "[profiles]\nidle = \"sleep 600\"\nco = \"sleep 600\"\nsp = \"sleep 600\"\n\
         [roster]\nlead = idle\n\
         [workspace]\nmain = lead\nlayout = lead-solo\nwatchdog = false\nchat = off\n",
    )
    .expect("solo config");
}

#[test]
fn init_default_proposes_solo_for_every_found_set() {
    let sets: &[&[&str]] = &[
        &["claude"],
        &["codex"],
        &["claude", "codex"],
        &["grok", "agy"],
        &["agy", "opencode"],
        &["opencode", "gemini"],
        &["gemini"],
    ];
    for (idx, tools) in sets.iter().enumerate() {
        let rig = InitRig::new(&format!("solo-{idx}"), tools);
        let (code, out, err) = rig.run(&["init", "--yes"]);
        assert_eq!(code, Some(0), "{tools:?}: {out}\n{err}");
        let text = std::fs::read_to_string(&rig.config).expect("written config");
        let cfg = parse_identity(&text).expect("valid INI");
        assert_eq!(cfg.main.as_deref(), Some("lead"), "{tools:?}");
        assert_eq!(cfg.workers, None, "{tools:?}\n{text}");
        assert_eq!(
            workspace_key_in(Path::new("config"), &text, "layout")
                .expect("layout")
                .as_deref(),
            Some("lead-solo"),
            "{tools:?}\n{text}"
        );
        assert!(cfg.roster.iter().any(|(r, _)| r == "lead"), "{tools:?}");
        assert!(
            cfg.roster.iter().any(|(r, _)| r == "orchestrator"),
            "{tools:?}"
        );
        assert!(!cfg.roster.iter().any(|(r, _)| r == "colead"), "{tools:?}");
    }
}

#[test]
fn init_colead_flags_opt_in_to_pair_including_claude_only_effort() {
    let cases: &[(&[&str], &[&str], &str)] = &[
        (&["claude", "codex"], &["--colead", "sol62x"], "sol62x"),
        (
            &["claude", "codex"],
            &["--colead-harness", "codex"],
            "sol62-high",
        ),
        (
            &["claude", "codex"],
            &["--colead-model", "gpt-6.1-sol"],
            "sol61-high",
        ),
        (
            &["claude", "codex"],
            &["--colead-effort", "low"],
            "sol62-low",
        ),
        (&["claude"], &["--colead-effort", "low"], "opus56-low"),
    ];
    for (idx, (tools, flags, expected_colead)) in cases.iter().enumerate() {
        let rig = InitRig::new(&format!("optin-{idx}"), tools);
        let mut args = vec!["init", "--yes"];
        args.extend_from_slice(flags);
        let (code, out, err) = rig.run(&args);
        assert_eq!(code, Some(0), "{flags:?}: {out}\n{err}");
        let text = std::fs::read_to_string(&rig.config).expect("written config");
        let cfg = parse_identity(&text).expect("valid INI");
        assert_eq!(cfg.workers.as_deref(), Some("colead"), "{text}");
        assert_eq!(
            workspace_key_in(Path::new("config"), &text, "layout")
                .expect("layout")
                .as_deref(),
            Some("lead-pair"),
            "{text}"
        );
        assert_eq!(
            cfg.roster_profile("colead"),
            Some(*expected_colead),
            "{flags:?}\n{text}"
        );
    }
}

#[test]
fn init_solo_flag_and_colead_conflict_keep_existing_behavior() {
    let rig = InitRig::new("solo-flag", &["claude", "codex"]);
    let (code, out, err) = rig.run(&["init", "--yes", "--solo"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let text = std::fs::read_to_string(&rig.config).expect("written config");
    let cfg = parse_identity(&text).expect("valid INI");
    assert_eq!(cfg.workers, None);
    assert!(!cfg.roster.iter().any(|(r, _)| r == "colead"));
    assert!(text.contains("layout = lead-solo\n"));

    for bad in [
        &["init", "--yes", "--solo", "--colead", "opus56x"][..],
        &["init", "--yes", "--solo", "--colead-effort", "low"][..],
    ] {
        let conflict = InitRig::new("solo-conflict", &["claude", "codex"]);
        let (code, _, _) = conflict.run(bad);
        assert_eq!(code, Some(2), "{bad:?}");
        assert!(!conflict.config.exists());
    }
}

#[test]
fn init_terminal_defaults_colead_to_solo_and_opts_in_on_typed_harness() {
    let default_solo = InitRig::new("term-solo", &["claude", "codex"]);
    default_solo.start_ui(&["--no-orchestrator", "--palette", "a"]);
    default_solo.answer("Lead harness", "");
    default_solo.answer("Lead model", "");
    default_solo.answer("Lead effort", "");
    let colead_prompt = default_solo.answer("Colead harness", "");
    assert!(colead_prompt.contains("[solo]"), "{colead_prompt}");
    default_solo.answer("May agents run commands", "yes");
    default_solo.wait_screen("Wrote config to");
    let solo_text = std::fs::read_to_string(&default_solo.config).expect("solo config");
    assert!(!solo_text.contains("\ncolead = "));
    assert!(solo_text.contains("layout = lead-solo\n"));

    let typed_pair = InitRig::new("term-pair", &["claude", "codex"]);
    typed_pair.start_ui(&["--no-orchestrator", "--palette", "a"]);
    typed_pair.answer("Lead harness", "");
    typed_pair.answer("Lead model", "");
    typed_pair.answer("Lead effort", "");
    typed_pair.answer("Colead harness [solo]", "codex");
    typed_pair.answer("Colead model", "");
    typed_pair.answer("Colead effort", "");
    typed_pair.answer("May agents run commands", "yes");
    typed_pair.wait_screen("Wrote config to");
    let pair_text = std::fs::read_to_string(&typed_pair.config).expect("pair config");
    assert!(pair_text.contains("\ncolead = sol62-high\n"));
    assert!(pair_text.contains("layout = lead-pair\n"));
}

#[test]
fn init_without_force_never_rewrites_existing_colead_config() {
    let rig = InitRig::new("keep-colead", &["claude", "codex"]);
    let existing = "[profiles]\np = \"sleep 600\"\n[roster]\nlead = p\ncolead = p\n\
                    [workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair\n";
    std::fs::create_dir_all(rig.config.parent().expect("parent")).expect("dir");
    std::fs::write(&rig.config, existing).expect("write existing");
    let (code, out, err) = rig.run(&["init", "--yes"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        std::fs::read_to_string(&rig.config).expect("kept"),
        existing
    );
    let proposed = std::fs::read_to_string(rig.config.with_file_name("config.proposed"))
        .expect("proposed file");
    assert!(proposed.contains("layout = lead-solo\n"));
    assert!(!proposed.contains("\ncolead = "));
}

#[test]
fn the_sample_config_is_solo_and_a_launch_on_it_records_the_solo_lead_role() {
    assert_eq!(DEFAULT_CONFIG, include_str!("../../config.sample"));
    let cfg = parse_identity(DEFAULT_CONFIG).expect("sample INI");
    assert_eq!(cfg.main.as_deref(), Some("lead"));
    assert_eq!(cfg.workers, None);
    assert!(!cfg.roster.iter().any(|(r, _)| r == "colead"));
    assert_eq!(
        workspace_key_in(Path::new("config"), DEFAULT_CONFIG, "layout")
            .expect("layout")
            .as_deref(),
        Some("lead-solo")
    );

    let rig = SessRig::new("seeded-launch");
    rig.install_claude();
    std::fs::write(&rig.config, DEFAULT_CONFIG).expect("the sample config");
    let (code, out, err) = rig.run(&["--local", "seedsolo", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let meta = rig.meta("seedsolo");
    assert!(meta.contains("seat.main=lead\n"), "{meta}");
    assert!(meta.contains("profile.main=fable52h\n"), "{meta}");
    assert!(!meta.contains("seat.worker.0="), "{meta}");
    let doc = context_document(
        &rig.dir("seedsolo"),
        "seedsolo",
        &rig.project.display().to_string(),
        "main",
        &[rig.config],
    );
    assert!(doc.contains("LEAD ROLE:"), "{doc}");
    assert!(!doc.contains("LEADERSHIP PEER:"), "{doc}");
}

#[test]
fn fresh_colead_flag_on_solo_config_launches_and_resumes_pair() {
    let rig = SessRig::new("fresh-colead");
    solo_launch_config(&rig);
    let (code, out, err) = rig.run(&["--local", "pairfresh", "--colead", "co", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let meta = rig.meta("pairfresh");
    assert!(meta.contains("seat.main=lead\n"), "{meta}");
    assert!(meta.contains("seat.worker.0=colead\n"), "{meta}");
    assert!(meta.contains("profile.worker.0=co\n"), "{meta}");
    assert!(meta.contains("layout=lead-pair\n"), "{meta}");

    for slot in ["main", "worker.0"] {
        let doc = context_document(
            &rig.dir("pairfresh"),
            "pairfresh",
            &rig.project.display().to_string(),
            slot,
            std::slice::from_ref(&rig.config),
        );
        assert!(doc.contains("LEADERSHIP PEER:"), "{slot}: {doc}");
        assert!(!doc.contains("LEAD ROLE:"), "{slot}: {doc}");
    }

    assert!(rig.tmux(&["kill-session", "-t", "=pairfresh"]).0);
    let (code, out, err) = rig.run(&["--local", "pairfresh", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let resumed = rig.meta("pairfresh");
    assert!(resumed.contains("seat.worker.0=colead\n"), "{resumed}");
    assert!(resumed.contains("profile.worker.0=co\n"), "{resumed}");
    assert!(resumed.contains("layout=lead-pair\n"), "{resumed}");
}

#[test]
fn fresh_colead_at_client_synthesizes_bare_profile_and_binds_client() {
    let rig = SessRig::new("fresh-colead-at");
    rig.install_claude();
    std::fs::create_dir_all(rig.home.join(".claude-work")).expect("work store");
    let claude_bin = rig.bin.join("claude");
    std::fs::write(
        &rig.config,
        format!(
            "[clients]\nclaude = {0}\ncc-work = {0} config_home=$HOME/.claude-work\n\
             [profiles]\nsol62x = \"claude --model claude-opus-5-5\"\n\
             [roster]\nlead = sol62x\n\
             [workspace]\nmain = lead\nlayout = lead-solo\nwatchdog = false\nchat = off\n",
            claude_bin.display()
        ),
    )
    .expect("client solo config");

    let (code, out, err) = rig.run(&[
        "--local",
        "pairclient",
        "--colead",
        "sol62x@cc-work",
        "--no-attach",
    ]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let meta = rig.meta("pairclient");
    assert!(meta.contains("seat.worker.0=colead\n"), "{meta}");
    assert!(meta.contains("profile.worker.0=sol62x\n"), "{meta}");
    assert!(meta.contains("client.worker.0=cc-work\n"), "{meta}");
    assert!(meta.contains("layout=lead-pair\n"), "{meta}");

    assert!(rig.tmux(&["kill-session", "-t", "=pairclient"]).0);
    let (code, out, err) = rig.run(&["--local", "pairclient", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(rig.meta("pairclient").contains("client.worker.0=cc-work\n"));
}

#[test]
fn colead_flag_keeps_configured_pair_and_refuses_other_workers_and_solo() {
    let pair = SessRig::new("cfg-pair");
    std::fs::write(
        &pair.config,
        "[profiles]\nidle = \"sleep 600\"\nalt = \"tail -f /dev/null\"\n\
         [roster]\nlead = idle\ncolead = idle\n\
         [workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair\nwatchdog = false\nchat = off\n",
    )
    .expect("pair config");
    let (code, out, err) = pair.run(&["--local", "cfgpair", "--colead", "alt", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(pair.meta("cfgpair").contains("profile.worker.0=alt\n"));

    let other = SessRig::new("other-workers");
    std::fs::write(
        &other.config,
        "[profiles]\nidle = \"sleep 600\"\nalt = \"sleep 600\"\n\
         [roster]\nlead = idle\nbuilder = idle\n\
         [workspace]\nmain = lead\nworkers = builder\nlayout = vertical\nwatchdog = false\nchat = off\n",
    )
    .expect("other workers config");
    let (code, _, err) = other.run(&["--local", "otherw", "--colead", "alt", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(!other.dir("otherw").exists(), "{err}");

    let conflict = SessRig::new("solo-colead-conflict");
    solo_launch_config(&conflict);
    let (code, _, err) = conflict.run(&[
        "--local",
        "badmix",
        "--solo",
        "--colead",
        "co",
        "--no-attach",
    ]);
    assert_eq!(code, Some(2));
    assert_eq!(
        err,
        "Error: '--solo' starts the lead alone; drop --colead/--seat <worker>.\n"
    );
}

#[test]
fn recorded_solo_resume_refuses_colead_without_mutation() {
    let rig = SessRig::new("solo-resume-colead");
    solo_launch_config(&rig);
    let (code, out, err) = rig.run(&["--local", "solosess", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(rig.tmux(&["kill-session", "-t", "=solosess"]).0);

    let before = rig.meta("solosess");
    let (code, _, err) = rig.run(&["--local", "solosess", "--colead", "co", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(err.contains("Error:"), "{err}");
    assert!(err.contains("recorded solo"), "{err}");
    assert_eq!(rig.meta("solosess"), before);
    assert!(rig.panes("solosess").is_empty());
}

/// Record `saved` workers and the `spawned` rows, stop, plan `edited` workers instead and resume.
/// No name may take two seats: the raw rows decide, because the parser drops a doubled name. The
/// resume brings back every recorded seat, with a pane for each row, or it refuses with the record
/// unchanged and no session. Answers what a refusal said.
fn edited_resume([tag, layout, saved, spawned, edited]: [&str; 5]) -> Option<String> {
    let rig = SessRig::new(tag);
    let launch = |workers: &str| {
        let text = format!(
            "[profiles]\nidle = \"sleep 600\"\n\
             [roster]\nlead = idle\ncolead = idle\nscout = idle\naide = idle\n\
             [workspace]\nmain = lead\nworkers = {workers}\nlayout = {layout}\n\
             watchdog = false\nchat = off\n"
        );
        std::fs::write(&rig.config, text).expect("roster config");
        rig.run(&["--local", "edited", "--no-attach"])
    };
    let list = |format| rig.tmux(&["list-panes", "-s", "-t", "=edited", "-F", format]);
    let seats = |text: &str| {
        let seat = |line: &&str| line.starts_with("seat.") && !line.starts_with("seat.=");
        let mut rows: Vec<_> = text.lines().filter(seat).map(str::to_owned).collect();
        rows.sort();
        rows
    };
    let (code, out, err) = launch(saved);
    assert_eq!(code, Some(0), "{out}\n{err}");
    // A seat that runs its tool has written its last row.
    let tools = "#{?@ae_slot,#{pane_current_command},sleep}";
    let settled = |out: &str| out.lines().all(|tool| tool == "sleep");
    observe(|_| list(tools), &[], Instant::now() + PANE_WAIT, settled);
    assert!(rig.tmux(&["kill-session", "-t", "=edited"]).0);
    let before = rig.meta("edited") + spawned;
    let recorded = seats(&before);
    assert_eq!(Meta::parse(&before).roster().len(), recorded.len());
    std::fs::write(rig.dir("edited").join("meta"), &before).expect("stopped record");

    let (code, _, err) = launch(edited);
    let after = rig.meta("edited");
    let rows = seats(&after);
    let names: BTreeSet<_> = rows.iter().map(|row| row.split('=').next_back()).collect();
    assert_eq!(names.len(), rows.len(), "{code:?} {rows:?}\n{err}");
    if code == Some(0) {
        assert!(recorded.iter().all(|row| rows.contains(row)), "{rows:?}");
        assert_eq!(seats(&list("seat.#{@ae_slot}=#{@ae_agent}").1), rows);
        return None;
    }
    assert!(matches!(code, Some(1 | 2)), "{code:?}: {err}");
    assert_eq!(after, before, "{err}");
    assert!(!rig.tmux(&["has-session", "-t", "=edited"]).0, "{err}");
    Some(err)
}

#[test]
fn a_worker_planned_before_a_recorded_colead_never_doubles_the_colead() {
    if let Some(why) = edited_resume(["front", "lead-pair", "colead", "", "aide, colead"]) {
        assert!(why.contains("colead"), "{why}");
    }
}

#[test]
fn a_worker_planned_before_two_recorded_workers_never_doubles_the_last() {
    let cell = ["two", "vertical", "colead, aide", "", "scout, colead, aide"];
    if let Some(why) = edited_resume(cell) {
        assert!(why.contains("aide"), "{why}");
    }
}

#[test]
fn a_recorded_spawned_worker_planned_as_a_standing_one_never_has_two_seats() {
    let spawned = "seat.spawned.0=scout\nprofile.spawned.0=idle\nagent_bin.spawned.0=sleep\n\
                   harness_session.spawned.0=pending\n";
    if let Some(why) = edited_resume(["again", "vertical", "colead", spawned, "colead, scout"]) {
        assert!(why.contains("scout"), "{why}");
    }
}

#[test]
fn a_reordered_or_distinct_worker_list_resumes_the_recorded_seats() {
    let swap = edited_resume(["swap", "vertical", "colead, scout", "", "scout, colead"]);
    let grow = edited_resume(["grow", "lead-pair", "colead", "", "colead, aide"]);
    assert_eq!((swap, grow), (None, None));
}

#[test]
fn solo_lead_card_requires_spawned_second_read_and_retire() {
    let scratch = OwnedScratch::root("leadsolo-card", "solo");
    let dir = scratch.path();
    std::fs::write(
        dir.join("meta"),
        "mode=local\nlayout=lead-solo\nschema=2\nseat.main=lead\n",
    )
    .expect("solo meta");
    let doc = context_document(dir, "s", "/w", "main", &[]);
    let start = doc.find("LEAD ROLE:").expect("LEAD ROLE section");
    let end = doc[start..]
        .find("CHAT TURNS:")
        .map_or(doc.len(), |off| start + off);
    let clause = doc[start..end].to_lowercase();
    for phrase in [
        "second read",
        "significant plan, research, design or debugging decision",
        "second opinion",
        "spawn",
        "another provider",
        "retire",
        "after its verdict",
    ] {
        assert!(clause.contains(phrase), "missing {phrase:?} in: {clause}");
    }
    let worker = context_document(dir, "s", "/w", "worker.1", &[]);
    assert!(!worker.contains("LEAD ROLE:"));
    assert!(!worker.to_lowercase().contains("second read"));
}

#[test]
fn rule_11_and_peer_role_stay_byte_identical_and_pair_gets_peer_card() {
    let scratch = OwnedScratch::root("leadsolo-pins", "pins");
    let solo = scratch.join("solo");
    let pair = scratch.join("pair");
    std::fs::create_dir_all(&solo).expect("solo dir");
    std::fs::create_dir_all(&pair).expect("pair dir");
    std::fs::write(
        solo.join("meta"),
        "mode=local\nlayout=lead-solo\nschema=2\nseat.main=lead\n",
    )
    .expect("solo meta");
    let global = scratch.join("lean-off");
    std::fs::write(&global, "[features]\nlean = off\n").expect("global config");
    std::fs::write(
        pair.join("meta"),
        format!(
            "config={}\nmode=local\nlayout=lead-pair\nschema=2\nseat.main=lead\nseat.worker.0=colead\n",
            global.display()
        ),
    )
    .expect("pair meta");

    let solo_main = context_document(&solo, "s", "/w", "main", &[]);
    assert!(solo_main.contains(RULE_11_PIN));
    assert!(solo_main.contains("LEAD ROLE:"));
    assert!(!solo_main.contains("LEADERSHIP PEER:"));

    for slot in ["main", "worker.0"] {
        let doc = context_document(&pair, "s", "/w", slot, &[]);
        assert!(doc.contains(RULE_11_PIN), "{slot}");
        assert!(doc.contains(PEER_ROLE_PIN), "{slot}");
        assert!(!doc.contains("LEAD ROLE:"), "{slot}");
    }
}

fn open_console_on(rig: &WriterRig, pair: bool) -> String {
    let uuid = "0199c0de-aaaa-4890-abcd-ef0123456789";
    let dir = &rig.tool.dir;
    let sock = rig.socket.display();
    let mut meta = format!(
        "session={}\nmode=local\nsession_id={uuid}\nlayout={}\n\
         tmux_server_kind=socket\ntmux_server={sock}\n\
         seat.main=lead\nagent_bin.main=codex\nlaunch_id.main=tok-rig\n",
        rig.home,
        if pair { "lead-pair" } else { "lead-solo" }
    );
    if pair {
        meta.push_str(
            "seat.worker.0=colead\nagent_bin.worker.0=codex\nlaunch_id.worker.0=tok-co\n",
        );
    }
    std::fs::write(dir.join("meta"), meta).expect("console meta");
    std::fs::write(rig.root.join("config"), "").expect("empty config");
    std::fs::write(dir.join(".launch-attempt"), "1790000000").expect("stamp");
    let srv = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(rig.socket.clone()));
    let run_t = |args: &[&str]| {
        let mut v = ae::tmux::server_args(&srv);
        v.extend(args.iter().map(|s| (*s).to_owned()));
        assert!(run_tmux(&v, &rig.root).0, "{args:?}");
    };
    run_t(&["set-option", "-t", &rig.home, "@ae_session_uuid", uuid]);
    run_t(&["set-option", "-t", &rig.home, "@ae_look", "off"]);
    run_t(&["set-option", "-t", &rig.home, "@ae_motion", "off"]);
    run_t(&[
        "set-option",
        "-t",
        &rig.home,
        "@ae_main_pane",
        &rig.tool.pane,
    ]);
    run_t(&[
        "set-option",
        "-p",
        "-t",
        &rig.tool.pane,
        "@ae_agent",
        "lead",
    ]);
    let out = ae()
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env("TMUX", format!("{sock},1,0"))
        .env("TMUX_PANE", &rig.tool.pane)
        .arg("_console")
        .output()
        .expect("spawn _console");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut list = ae::tmux::server_args(&srv);
    list.extend(
        [
            "list-panes",
            "-s",
            "-t",
            &rig.home,
            "-F",
            "#{pane_id}|#{@ae_console}",
        ]
        .map(str::to_owned),
    );
    let (_, panes) = run_tmux(&list, &rig.root);
    let cpane = panes
        .lines()
        .find_map(|r| {
            r.split_once('|')
                .and_then(|(p, m)| (m == uuid).then(|| p.to_owned()))
        })
        .expect("console pane");
    let until = Instant::now() + PANE_WAIT;
    while Instant::now() < until {
        let mut cap = ae::tmux::server_args(&srv);
        cap.extend(["capture-pane", "-p", "-t", &cpane].map(str::to_owned));
        if run_tmux(&cap, &rig.root).1.contains("to lead>") {
            return cpane;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("console prompt never appeared");
}

fn send_console_line(rig: &WriterRig, cpane: &str, text: &str) -> Event {
    let before = std::fs::read_to_string(rig.tool.dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .count();
    let srv = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(rig.socket.clone()));
    let mut send = ae::tmux::server_args(&srv);
    send.extend(["send-keys", "-l", "-t", cpane, text].map(str::to_owned));
    assert!(run_tmux(&send, &rig.root).0);
    let mut enter = ae::tmux::server_args(&srv);
    enter.extend(["send-keys", "-t", cpane, "Enter"].map(str::to_owned));
    assert!(run_tmux(&enter, &rig.root).0);
    let deadline = Instant::now() + PANE_WAIT;
    loop {
        assert!(Instant::now() < deadline, "console ask never recorded");
        let log = std::fs::read_to_string(rig.tool.dir.join("events.jsonl")).unwrap_or_default();
        if let Some(ev) = log
            .lines()
            .skip(before)
            .filter_map(|l| Event::parse_line(l).ok())
            .find(|e| e.actor == "console:local" && e.action == "ask" && e.reference.is_some())
        {
            return ev;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn routing_chat_actual_delivery_to_main_in_solo_and_pair_control() {
    let solo = WriterRig::new("chat-solo");
    let cpane = open_console_on(&solo, false);
    let ask = send_console_line(&solo, &cpane, "hello solo delivery");
    assert_eq!(ask.target.as_deref(), Some("lead"));
    assert_eq!(ask.target_slot, RoutingMember::Value("main".to_owned()));
    let body = std::fs::read_to_string(ask.body_file.as_deref().expect("body_file")).expect("body");
    assert!(
        body.contains("from human:chat: hello solo delivery\n"),
        "{body}"
    );
    assert!(solo.tool.submitted().contains("hello solo delivery"));

    let pair = WriterRig::new("chat-pair");
    let cpane = open_console_on(&pair, true);
    let co_recv = pair.root.join("colead-received");
    let co_ent = pair.root.join("colead-enters");
    std::fs::write(&co_recv, "").expect("co recv");
    std::fs::write(&co_ent, "").expect("co ent");
    let co_ctrl = pair.root.join("colead-control");
    let srv = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(pair.socket.clone()));
    let mut mk = ae::tmux::server_args(&srv);
    mk.extend(
        [
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &format!("={}:", pair.home),
            "-n",
            "colead",
            "perl",
            pair.root.join("faketui.pl").to_str().expect("p"),
            co_recv.to_str().expect("r"),
            co_ent.to_str().expect("e"),
            "400",
            "codex",
            "0",
            "",
            co_ctrl.to_str().expect("c"),
        ]
        .map(str::to_owned),
    );
    let (ok, co_pane) = run_tmux(&mk, &pair.root);
    assert!(ok, "{co_pane}");
    let co_pane = co_pane.trim().to_owned();
    for (k, v) in [("@ae_slot", "worker.0"), ("@ae_agent", "colead")] {
        let mut st = ae::tmux::server_args(&srv);
        st.extend(["set-option", "-p", "-t", &co_pane, k, v].map(str::to_owned));
        assert!(run_tmux(&st, &pair.root).0);
    }
    wait_fake_drawn(
        |args| {
            let mut full = ae::tmux::server_args(&srv);
            full.extend(args.iter().map(|s| (*s).to_owned()));
            run_tmux(&full, &pair.root)
        },
        &co_pane,
        &co_ctrl,
    );
    let p_ask = send_console_line(&pair, &cpane, "@colead hello pair colead");
    assert_eq!(p_ask.target.as_deref(), Some("colead"));
    assert_eq!(
        p_ask.target_slot,
        RoutingMember::Value("worker.0".to_owned())
    );
    let until = Instant::now() + PANE_WAIT;
    while Instant::now() < until {
        if std::fs::read_to_string(&co_recv)
            .unwrap_or_default()
            .contains("hello pair colead")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        std::fs::read_to_string(&co_recv)
            .expect("co")
            .contains("hello pair colead")
    );
}

#[test]
fn routing_telegram_plain_session_routes_to_main_and_colead_refuses_with_pair_control() {
    let solo = RunningSession {
        name: "solo".to_owned(),
        dir: PathBuf::from("/tmp/solo"),
        session_id: "0199c0de-1111-4111-8111-111111111111".to_owned(),
        meta_agent: false,
        main: Some("claude:lead".to_owned()),
        agents: vec!["claude:lead".to_owned()],
        pair: vec!["lead".to_owned()],
        last_active: Some(1_780_000_000),
    };
    let pair = RunningSession {
        name: "pair".to_owned(),
        dir: PathBuf::from("/tmp/pair"),
        session_id: "0199c0de-2222-4111-8111-111111111111".to_owned(),
        meta_agent: false,
        main: Some("claude:lead".to_owned()),
        agents: vec!["claude:lead".to_owned(), "codex:colead".to_owned()],
        pair: vec!["lead".to_owned(), "colead".to_owned()],
        last_active: Some(1_780_000_000),
    };
    let sessions = [solo, pair];
    let now = 1_780_000_010;
    for msg_text in ["@solo:colead hi", "/use solo colead"] {
        match decide(
            Inbound {
                text: msg_text,
                reply_to: None,
            },
            &sessions,
            &Sticky::Unset,
            &TgSeat::Vacant,
            now,
        ) {
            Route::Answer(reply) | Route::Refused { notice: reply, .. } => {
                assert!(reply.contains("not a lead-pair seat"), "{reply}");
                assert!(reply.contains("(lead)"), "{reply}");
            }
            other => panic!("{msg_text} -> {other:?}"),
        }
    }
    for (inbound, expected_chosen) in [
        (
            Inbound {
                text: "@solo plain hello",
                reply_to: None,
            },
            Chosen::Explicit,
        ),
        (
            Inbound {
                text: "reply body",
                reply_to: Some("[solo] human:chat\norig"),
            },
            Chosen::Reply,
        ),
    ] {
        match decide(inbound, &sessions, &Sticky::Unset, &TgSeat::Vacant, now) {
            Route::Chat { target, chosen, .. } => {
                assert_eq!(target.session, "solo");
                assert_eq!(target.seat, None);
                assert_eq!(chosen, expected_chosen);
            }
            other => panic!("solo plain -> {other:?}"),
        }
    }
    let use_solo = decide(
        Inbound {
            text: "/use solo",
            reply_to: None,
        },
        &sessions,
        &Sticky::Unset,
        &TgSeat::Vacant,
        now,
    );
    assert!(
        matches!(use_solo, Route::Use { ref session, ref agent } if session == "solo" && agent == "*")
    );
    let sticky_solo = Sticky::Set {
        session: "solo".to_owned(),
        agent: "*".to_owned(),
    };
    assert!(matches!(
        decide(Inbound { text: "sticky hi", reply_to: None }, &sessions, &sticky_solo, &TgSeat::Vacant, now),
        Route::Chat { ref target, chosen: Chosen::Sticky, .. } if target.session == "solo" && target.seat.is_none()
    ));
    assert!(matches!(
        decide(Inbound { text: "@pair:colead hi", reply_to: None }, &sessions, &Sticky::Unset, &TgSeat::Vacant, now),
        Route::Chat { ref target, .. } if target.session == "pair" && target.seat.as_deref() == Some("colead")
    ));
    assert!(matches!(
        decide(Inbound { text: "/use pair colead", reply_to: None }, &sessions, &Sticky::Unset, &TgSeat::Vacant, now),
        Route::Use { ref session, ref agent } if session == "pair" && agent == "colead"
    ));
}

#[test]
fn routing_relay_solo_bare_delivers_to_main_and_pair_control() {
    let solo = RelayRig::dispatcher("rly-solo");
    let target_meta = solo.owner.tool.dir.join("meta");
    let meta = std::fs::read_to_string(&target_meta).expect("meta");
    let solo_meta = meta
        .replace("layout=lead-pair\n", "layout=lead-solo\n")
        .replace("seat.worker.0=colead\n", "")
        .replace("agent_bin.worker.0=codex\n", "")
        .replace("launch_id.worker.0=tok-peer\n", "")
        .replace("context.worker.0=1\n", "");
    std::fs::write(&target_meta, solo_meta).expect("solo meta");
    let id = solo.ask("owner bare solo words");
    let asks = solo.asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].reference.as_deref(), Some(id.as_str()));
    assert_eq!(asks[0].target_slot, RoutingMember::Value("main".to_owned()));
    assert!(solo.sent().contains("owner bare solo words"));
    assert!(!solo.keys().is_empty());

    let keys_before = solo.keys();
    let (code, _, err) = solo.run(&[
        &format!("{}:colead", solo.owner.home),
        "--quote",
        "no colead in solo",
        "--task",
        "do work",
    ]);
    assert_ne!(code, Some(0));
    assert!(err.contains("lead-pair seat (lead)"), "{err}");
    assert_eq!(solo.asks().len(), 1);
    assert_eq!(solo.keys(), keys_before);

    let pair = RelayRig::dispatcher("rly-pair");
    let pm_path = pair.owner.tool.dir.join("meta");
    let p_meta = std::fs::read_to_string(&pm_path).expect("p meta");
    let peer_file = pair.world.root.join("peer-receipt");
    std::fs::write(&peer_file, "").expect("peer file");
    let cmd = format!(
        "printf '> '; stty raw -echo; exec cat -u > {}",
        peer_file.display()
    );
    let (ok, co_pane) = pair.world.tmux(
        "new-window -d -P -F #{pane_id} -t",
        &[&pair.owner.home, &cmd],
    );
    assert!(ok);
    pair.world.stamp(co_pane.trim(), "worker.0", "colead");
    std::fs::write(
        &pm_path,
        p_meta.replace("agent_bin.worker.0=codex", "agent_bin.worker.0=gemini"),
    )
    .expect("pair meta");
    let out = pair.run(&[
        &format!("{}:colead", pair.owner.home),
        "--quote",
        "owner pair peer words",
        "--task",
        "Carry out the owner's request.",
    ]);
    assert_eq!(
        out.0,
        Some(1),
        "unmodelled peer delivery is uncertain: {}",
        out.2
    );
    let asks = pair.asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(
        asks[0].target_slot,
        RoutingMember::Value("worker.0".to_owned())
    );
    let deadline = Instant::now() + PANE_WAIT;
    while Instant::now() < deadline
        && !std::fs::read_to_string(&peer_file)
            .unwrap_or_default()
            .contains("owner pair peer words")
    {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        std::fs::read_to_string(&peer_file)
            .expect("peer")
            .contains("owner pair peer words")
    );
}

fn write_quota_cache(path: &Path, used: u8, observed_at: i64) {
    let reset = ae::time::Timestamp::from_epoch(observed_at + 7_200);
    std::fs::write(
        path,
        format!(
            "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{},\"utilization\":{{\"limits\":[{{\"kind\":\"session\",\"group\":\"session\",\"percent\":{used},\"resets_at\":\"{reset}\",\"scope\":null}}]}}}}}}\n",
            observed_at * 1_000,
        ),
    )
    .expect("claude quota cache");
}

fn next_tick(after: i64) -> i64 {
    let deadline = Instant::now() + PANE_WAIT;
    loop {
        let now = ae::time::Timestamp::now().epoch();
        if now > after {
            return now;
        }
        assert!(Instant::now() < deadline, "wall clock stuck");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn await_q_trace(trace: &Path, offset: &mut usize, value: u8) {
    let needle = format!("observed max={value}");
    let deadline = Instant::now() + PANE_WAIT;
    loop {
        let log = std::fs::read_to_string(trace).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        if lines[*offset..].iter().any(|l| l.contains(&needle)) {
            *offset = lines.len();
            return;
        }
        *offset = lines.len();
        assert!(
            Instant::now() < deadline,
            "missing quota trace {needle}: {log}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run_quota_probe(tag: &str, meta_extra: &str, with_colead_pane: bool, samples: &[u8]) -> String {
    let rig = SessRig::new(tag);
    let tool_home = rig.scratch.join("tool-home");
    std::fs::create_dir_all(&tool_home).expect("tool home");
    std::fs::write(
        &rig.config,
        "[profiles]\ncl = claude\n[workspace]\nquota = on\n",
    )
    .expect("cfg");
    let dir = rig.dir(tag);
    std::fs::create_dir_all(&dir).expect("dir");
    let delivered = dir.join("delivered");
    let send = dir.join("send");
    std::fs::write(
        &send,
        "#!/bin/sh\nprintf '%s %s %s %s\\n' \"${AE_SENDER_OVERRIDE:-none}\" \"${_AE_EVENT_ACTION:-none}\" \"$1\" \"$2\" >> \"$(dirname \"$0\")/delivered\"\nexit 0\n",
    )
    .expect("fake send");
    std::fs::set_permissions(&send, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    super::warm::script(&send);
    let (_, main_p) = rig.tmux(&[
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        tag,
        "exec cat",
    ]);
    let uuid = "0199c0de-cccc-4111-8111-111111111111";
    rig.tmux(&["set-option", "-t", tag, "@ae_session_uuid", uuid]);
    rig.tmux(&["set-option", "-p", "-t", main_p.trim(), "@ae_slot", "main"]);
    rig.tmux(&["set-option", "-p", "-t", main_p.trim(), "@ae_agent", "lead"]);
    if with_colead_pane {
        let (_, co_p) = rig.tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            tag,
            "exec cat",
        ]);
        rig.tmux(&[
            "set-option",
            "-p",
            "-t",
            co_p.trim(),
            "@ae_slot",
            "worker.0",
        ]);
        rig.tmux(&["set-option", "-p", "-t", co_p.trim(), "@ae_agent", "colead"]);
    }
    std::fs::write(
        dir.join("meta"),
        format!(
            "session={tag}\nsession_id={uuid}\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=lead\nagent_bin.main=claude\nlaunch_id.main=tok-q\nquota_every_secs=1\nquota=on\n{meta_extra}",
            rig.sock.display()
        ),
    )
    .expect("meta");
    let cache = tool_home.join(".claude.json");
    let mut ts = ae::time::Timestamp::now().epoch();
    write_quota_cache(&cache, samples[0], ts);
    let trace = rig.scratch.join("quota.trace");
    let mut child = rig
        .command(&[
            "_watchdog-run",
            &dir.display().to_string(),
            "--interval",
            "1",
            "--stale-secs",
            "999999",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &tool_home)
        .env("AE_TEST_QUOTA_TRACE", &trace)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("watchdog");
    let mut off = 0;
    await_q_trace(&trace, &mut off, samples[0]);
    for &pct in &samples[1..] {
        ts = next_tick(ts);
        write_quota_cache(&cache, pct, ts);
        await_q_trace(&trace, &mut off, pct);
    }
    let _ = rig.tmux(&["kill-session", "-t", &format!("={tag}")]);
    let _ = child.kill();
    let _ = child.wait();
    std::fs::read_to_string(&delivered).unwrap_or_default()
}

#[test]
fn routing_quota_advisories_calibrate_pair_against_solo_and_dropped_pair() {
    let pair = run_quota_probe(
        "q-pair",
        "layout=lead-pair\nseat.worker.0=colead\nagent_bin.worker.0=claude\nlaunch_id.worker.0=tok-co\n",
        true,
        &[79, 80],
    );
    assert!(
        pair.lines()
            .any(|l| l.starts_with("watchdog quota-advisory lead ")),
        "{pair}"
    );
    assert!(
        pair.lines()
            .any(|l| l.starts_with("watchdog quota-advisory colead ")),
        "{pair}"
    );

    for (tag, layout) in [
        ("q-solo", "layout=lead-solo\n"),
        ("q-dropped", "layout=lead-pair\n"),
    ] {
        let receipt = run_quota_probe(tag, layout, false, &[79, 80, 95]);
        let adv: Vec<&str> = receipt
            .lines()
            .filter(|l| l.starts_with("watchdog quota-advisory lead "))
            .collect();
        assert_eq!(adv.len(), 2, "{tag}: {receipt}");
        assert!(adv[0].contains("80%"), "{tag}: {}", adv[0]);
        assert!(adv[1].contains("95%"), "{tag}: {}", adv[1]);
        assert!(!receipt.contains("colead"), "{tag}: {receipt}");
    }
}

#[test]
fn drop_idle_outside_no_owed_succeeds_without_prompt_and_marks_owed_charter() {
    let rig = SessRig::new("drop-idle");
    let colead_pane = rig.plant_pair("dropidle");
    rig.declare_as("dropidle", &colead_pane, &["done", "finished"]);
    let dir = rig.dir("dropidle");
    assert!(ae::run::started_marker(&dir, "worker.0").exists());
    let pre_meta = rig.meta("dropidle");
    let work_dir = pre_meta
        .lines()
        .find_map(|l| l.strip_prefix("work_dir="))
        .expect("work_dir")
        .to_owned();
    let launch_id = pre_meta
        .lines()
        .find_map(|l| l.strip_prefix("launch_id.main="))
        .expect("launch_id.main")
        .to_owned();
    let pair_doc = context_document(
        &dir,
        "dropidle",
        &work_dir,
        "main",
        std::slice::from_ref(&rig.config),
    );
    assert!(pair_doc.contains("LEADERSHIP PEER:"), "{pair_doc}");
    let pre_bytes = read_bytes(&dir).expect("pre meta bytes");
    assert!(
        !instructions_owed(
            &pre_bytes,
            "main",
            &launch_id,
            &sha256_hex(pair_doc.as_bytes())
        ),
        "pair instructions must be held before drop: {pre_meta}"
    );
    let (_, pre_list, _) = rig.run(&["list"]);
    assert!(!pre_list.contains("instructions stale"), "{pre_list}");
    let updates_before = rig
        .events("dropidle")
        .into_iter()
        .filter(|e| e.action == "instructions-update")
        .count();

    let (code, out, err) = rig.run(&["dropidle", "--solo", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!rig.pane_alive(&colead_pane), "colead pane killed");
    let meta = rig.meta("dropidle");
    assert!(!meta.contains("seat.worker.0="), "{meta}");
    assert!(!meta.contains("profile.worker.0="), "{meta}");
    assert!(meta.contains("seat.main=lead\n"), "{meta}");
    assert!(meta.contains("layout=lead-pair\n"), "{meta}");
    assert!(!ae::run::started_marker(&dir, "worker.0").exists());
    assert!(!ae::run::prompt_file(&dir, "worker.0").exists());
    assert!(
        rig.events_raw("dropidle")
            .lines()
            .any(|l| l.contains("\"action\":\"retire\"") && l.contains("colead dropped"))
    );
    let manifest = std::fs::read_to_string(dir.join("workspace.md")).expect("manifest");
    assert!(!manifest.contains("| colead |"), "{manifest}");
    let updates_after = rig
        .events("dropidle")
        .into_iter()
        .filter(|e| e.action == "instructions-update")
        .count();
    assert_eq!(updates_after, updates_before);

    let parsed = Meta::parse(&meta);
    let solo_doc = context_document(
        &dir,
        "dropidle",
        &work_dir,
        "main",
        std::slice::from_ref(&rig.config),
    );
    assert_ne!(solo_doc, pair_doc);
    assert!(solo_doc.contains("LEAD ROLE:"), "{solo_doc}");
    assert!(!solo_doc.contains("LEADERSHIP PEER:"), "{solo_doc}");
    let bytes = read_bytes(&dir).expect("meta bytes");
    assert!(
        instructions_owed(&bytes, "main", &launch_id, &sha256_hex(solo_doc.as_bytes())),
        "{parsed:?}"
    );
    let (_, list_out, _) = rig.run(&["list"]);
    assert!(list_out.contains("instructions stale"), "{list_out}");

    assert!(rig.tmux(&["kill-session", "-t", "=dropidle"]).0);
    let (res_code, _, res_err) = rig.run(&["dropidle", "--no-attach"]);
    assert_eq!(res_code, Some(0), "{res_err}");
    assert!(!rig.meta("dropidle").contains("seat.worker.0="));
}

#[test]
fn drop_inside_session_always_asks_attached_client_even_with_y() {
    let rig = SessRig::new("drop-inside");
    let colead_pane = rig.plant_pair("dropin");
    let lead_pane = rig.slot_pane("dropin", "main");
    rig.declare_as("dropin", &colead_pane, &["done", "finished"]);
    let before = rig.meta("dropin");
    let tmux = format!("{},1,0", rig.sock.display());

    for args in [
        &["dropin", "--solo", "--no-attach"][..],
        &["dropin", "--solo", "-y", "--no-attach"][..],
    ] {
        let (code, _, err) =
            rig.run_with_caller_env(args, Some(&tmux), Some(&lead_pane), Some("dropin"));
        assert_ne!(code, Some(0), "{args:?}");
        assert!(
            err.contains("attached") || err.contains("confirm"),
            "{args:?}: {err}"
        );
        assert!(rig.pane_alive(&colead_pane));
        assert_eq!(rig.meta("dropin"), before);
    }

    let ctrl = rig.attach_client("dropin", "viewer-in");
    let (code, out, err) = std::thread::scope(|scope| {
        let wait = scope.spawn(|| {
            rig.run_with_caller_env(
                &["dropin", "--solo", "-y", "--no-attach"],
                Some(&tmux),
                Some(&lead_pane),
                Some("dropin"),
            )
        });
        let mut prompt = String::new();
        let until = Instant::now() + PANE_WAIT;
        while Instant::now() < until {
            let (_, s) = rig.tmux(&["capture-pane", "-p", "-t", &ctrl]);
            if s.contains("(y/n)") || s.contains("[y/N]") {
                prompt = s;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(!prompt.is_empty(), "client confirm prompt missing");
        assert!(rig.pane_alive(&colead_pane), "killed before client y");
        assert!(rig.tmux(&["send-keys", "-t", &ctrl, "y"]).0);
        wait.join().expect("join")
    });
    assert_eq!(code, Some(0), "{out}\n{err}");
    let until = Instant::now() + PANE_WAIT;
    while Instant::now() < until && rig.pane_alive(&colead_pane) {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!rig.pane_alive(&colead_pane));
    let meta_until = Instant::now() + PANE_WAIT;
    while Instant::now() < meta_until && rig.meta("dropin").contains("seat.worker.0=") {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!rig.meta("dropin").contains("seat.worker.0="));
}

#[test]
fn drop_refuses_caller_gates_and_partial_markers_even_with_y() {
    let rig = SessRig::new("drop-caller");
    let colead_pane = rig.plant_pair("dropcaller");
    let lead_pane = rig.slot_pane("dropcaller", "main");
    rig.declare_as("dropcaller", &colead_pane, &["done", "finished"]);
    let before = rig.meta("dropcaller");
    let valid_sock = format!("{},1,0", rig.sock.display());

    for (tmux, pane, ae_s) in [
        (Some(valid_sock.as_str()), None, None),
        (None, Some(lead_pane.as_str()), None),
        (Some("not-a-socket"), Some(lead_pane.as_str()), None),
        (None, None, Some("dropcaller")),
    ] {
        let (code, _, err) = rig.run_with_caller_env(
            &["dropcaller", "--solo", "-y", "--no-attach"],
            tmux,
            pane,
            ae_s,
        );
        assert_ne!(code, Some(0), "{tmux:?} {pane:?} {ae_s:?}");
        assert!(
            err.contains("Error:") && !err.contains("Nothing was dropped."),
            "{tmux:?}: {err}"
        );
        assert!(rig.pane_alive(&colead_pane));
        assert_eq!(rig.meta("dropcaller"), before);
    }

    let (code, _, _) = rig.run(&["dropcaller", "-y", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(rig.pane_alive(&colead_pane));
    assert_eq!(rig.meta("dropcaller"), before);
}

#[test]
fn drop_outside_idle_off_diagonals_and_y_bypass_on_live_fixture() {
    type NonIdleCase<'a> = (&'a [&'a str], (bool, bool, bool));
    let rig = SessRig::new("drop-nonidle");
    let colead_pane = rig.plant_pair("dropnonidle");

    let before_decl = rig.meta("dropnonidle");
    let (code, _, err) = rig.run(&["dropnonidle", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0), "missing declaration must refuse");
    assert!(err.contains("Nothing was dropped."), "{err}");
    assert!(rig.pane_alive(&colead_pane));
    assert_eq!(rig.meta("dropnonidle"), before_decl);

    let cases: &[NonIdleCase<'_>] = &[
        (&["done", "finished"], (true, false, false)),
        (&["working", "running task"], (false, false, false)),
        (&["working", "running task"], (true, false, false)),
        (
            &[
                "waiting-agent",
                "--on",
                "lead",
                "waiting on lead to complete the review of the session plan and confirm the next handoff step",
            ],
            (false, false, false),
        ),
        (
            &[
                "blocked",
                "blocked on external CI service availability check recorded in the session fixture status file",
            ],
            (false, false, false),
        ),
        (&["done", "finished"], (false, true, false)),
        (&["done", "finished"], (false, false, true)),
    ];
    for (decl, (busy, draft, trust)) in cases {
        rig.declare_as("dropnonidle", &colead_pane, decl);
        rig.set_colead_frame(*busy, *draft, *trust);
        let before = rig.meta("dropnonidle");
        let (code, _, err) = rig.run(&["dropnonidle", "--solo", "--no-attach"]);
        assert_ne!(code, Some(0), "{decl:?} {busy}/{draft}/{trust}");
        assert!(err.contains("Nothing was dropped."), "{decl:?}: {err}");
        assert!(rig.pane_alive(&colead_pane));
        assert_eq!(rig.meta("dropnonidle"), before);
    }

    rig.declare_as("dropnonidle", &colead_pane, &["done", "finished"]);
    rig.set_colead_frame(false, false, false);
    let (code, out, err) = rig.run(&["dropnonidle", "--solo", "--no-attach"]);
    assert_eq!(
        code,
        Some(0),
        "positive idle calibration failed: {out}\n{err}"
    );
    assert!(!rig.pane_alive(&colead_pane));
    assert!(!rig.meta("dropnonidle").contains("seat.worker.0="));

    let busy_rig = SessRig::new("drop-busy-y");
    let b_pane = busy_rig.plant_pair("dropbusyy");
    busy_rig.declare_as("dropbusyy", &b_pane, &["working", "running task"]);
    busy_rig.set_colead_frame(true, false, false);
    let (code, out, err) = busy_rig.run(&["dropbusyy", "--solo", "-y", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!busy_rig.pane_alive(&b_pane));
    assert!(!busy_rig.meta("dropbusyy").contains("seat.worker.0="));
}

#[test]
fn drop_outside_refuses_a_finished_colead_whose_background_shell_runs() {
    let rig = SessRig::new("drop-shell");
    let pane = rig.plant_finished_pair("dropshell");
    rig.start_colead_shell(&pane);
    let (meta, events) = (rig.meta("dropshell"), rig.events_raw("dropshell"));

    let (code, out, err) = rig.run(&["dropshell", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0), "dropped a running shell: {out}\n{err}");
    assert!(err.contains("background work"), "{err}");
    assert!(err.contains("-y"), "{err}");
    assert!(err.contains("Nothing was dropped."), "{err}");
    assert!(rig.pane_alive(&pane));
    assert_eq!(rig.meta("dropshell"), meta);
    assert_eq!(rig.events_raw("dropshell"), events);
}

#[test]
fn drop_outside_with_y_takes_a_finished_colead_whose_background_shell_runs() {
    let rig = SessRig::new("drop-shell-y");
    let pane = rig.plant_finished_pair("dropshelly");
    rig.start_colead_shell(&pane);

    let (code, out, err) = rig.run(&["dropshelly", "--solo", "-y", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!rig.pane_alive(&pane));
    assert!(!rig.meta("dropshelly").contains("seat.worker.0="));
}

#[test]
fn drop_outside_stops_when_a_background_shell_starts_after_the_first_check() {
    let rig = SessRig::new("drop-shell-late");
    let pane = rig.plant_finished_pair("dropshelllate");
    let (meta, events) = (rig.meta("dropshelllate"), rig.events_raw("dropshelllate"));
    let receipt = rig.start_shell_under_lock("dropshelllate", &pane);

    let (code, out, err) = rig.run(&["dropshelllate", "--solo", "--no-attach"]);
    // The receipt proves that the first check passed: only a launch whose drop
    // was agreed takes the lock and calls tmux under it.
    assert!(receipt.exists(), "no call under the lock: {out}\n{err}");
    assert_ne!(code, Some(0), "dropped a running shell: {out}\n{err}");
    assert!(err.contains("no longer proven idle"), "{err}");
    assert!(err.contains("background work"), "{err}");
    assert!(err.contains("Nothing was dropped."), "{err}");
    assert!(rig.pane_alive(&pane));
    assert_eq!(rig.meta("dropshelllate"), meta);
    assert_eq!(rig.events_raw("dropshelllate"), events);
}

#[test]
fn drop_outside_stale_done_refuses_and_waiting_user_drops() {
    let rig = SessRig::new("drop-stale-wait");
    let co_p = rig.plant_pair("dropstale");
    rig.declare_as("dropstale", &co_p, &["done", "prior launch done"]);
    let old_lid = rig
        .meta("dropstale")
        .lines()
        .find_map(|l| l.strip_prefix("launch_id.worker.0="))
        .expect("old launch_id")
        .to_owned();
    let cfg = std::fs::read_to_string(&rig.config).expect("read config");
    let colead_line = cfg
        .lines()
        .find(|l| l.starts_with("colead_p = "))
        .expect("colead_p");
    let colead_p2 = colead_line
        .replacen("colead_p = ", "colead_p2 = ", 1)
        .replace("AE_FAKE_TAG=colead ", "AE_FAKE_TAG=colead2 ");
    std::fs::write(
        &rig.config,
        cfg.replace("[roster]", &format!("{colead_p2}\n[roster]")),
    )
    .expect("add colead_p2");
    let (rc, rout, rerr) = rig.run(&["reseat", "dropstale", "colead", "--using", "colead_p2"]);
    assert_eq!(rc, Some(0), "{rout}\n{rerr}");
    let new_lid = rig
        .meta("dropstale")
        .lines()
        .find_map(|l| l.strip_prefix("launch_id.worker.0="))
        .expect("new launch_id")
        .to_owned();
    assert_ne!(new_lid, old_lid);
    rig.wait_drawn("colead2", "000");
    let co2 = rig.slot_pane("dropstale", "worker.0");
    let before = rig.meta("dropstale");
    let (code, _, err) = rig.run(&["dropstale", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0), "stale done from prior launch must refuse");
    assert!(err.contains("Nothing was dropped."), "{err}");
    assert!(rig.pane_alive(&co2));
    assert_eq!(rig.meta("dropstale"), before);

    rig.declare_as(
        "dropstale",
        &co2,
        &[
            "waiting-user",
            "waiting on the user to review the confirmation prompt and choose whether to proceed with drop",
        ],
    );
    let (ok_c, ok_out, ok_err) = rig.run(&["dropstale", "--solo", "--no-attach"]);
    assert_eq!(ok_c, Some(0), "{ok_out}\n{ok_err}");
    assert!(!rig.pane_alive(&co2));
    assert!(!rig.meta("dropstale").contains("seat.worker.0="));
}

#[test]
fn drop_refuses_unread_opencode_without_terminal() {
    let unread = SessRig::new("drop-unread");
    let (_, opencode_cmd, _) = unread.install_fakes();
    std::fs::write(
        &unread.config,
        format!(
            "[profiles]\noc = \"{opencode_cmd}\"\n\
             [roster]\nlead = oc\ncolead = oc\n\
             [workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair\nwatchdog = false\nchat = off\n"
        ),
    )
    .expect("unread config");
    let (code, _, err) = unread.run(&["--local", "dropunread", "--no-attach"]);
    assert_eq!(code, Some(0), "{err}");
    let u_pane = unread.slot_pane("dropunread", "worker.0");
    unread.declare_as("dropunread", &u_pane, &["done", "finished"]);
    let before = unread.meta("dropunread");
    let (code, _, err) = unread.run(&["dropunread", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(err.contains("Nothing was dropped."), "{err}");
    assert!(unread.pane_alive(&u_pane));
    assert_eq!(unread.meta("dropunread"), before);
}

fn spawn_solo_in_runner(rig: &SessRig, session: &str, tag: &str) -> (PathBuf, String) {
    let rc = rig.scratch.join(format!("{tag}.rc"));
    let script = rig.scratch.join(format!("{tag}.sh"));
    let sys_path = std::env::var("PATH").unwrap_or_default();
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nenv -u TMUX -u TMUX_PANE -u AE_SESSION HOME='{}' AE_HOME='{}' CONFIG_FILE='{}' \
             PATH='{}:{}' TMUX_TMPDIR='{}' AE_TMUX_SERVER_KIND=socket AE_TMUX_SERVER='{}' \
             AE_NO_AUTOSTART=1 '{}' '{}' --solo --no-attach\n\
             printf '%s\\n' \"$?\" > '{}'\nexec sleep 30\n",
            rig.home.display(),
            rig.state.display(),
            rig.config.display(),
            rig.bin.display(),
            sys_path,
            rig.scratch.path().display(),
            rig.sock.display(),
            env!("CARGO_BIN_EXE_ae"),
            session,
            rc.display()
        ),
    )
    .expect("runner script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let _ = rig.tmux(&["kill-session", "-t", "=runner"]);
    assert!(
        rig.tmux(&[
            "new-session",
            "-d",
            "-s",
            "runner",
            &format!("exec {}", script.display())
        ])
        .0
    );
    let deadline = Instant::now() + PANE_WAIT;
    while Instant::now() < deadline {
        let (_, screen) = rig.tmux(&["capture-pane", "-p", "-t", "=runner:0.0"]);
        if screen.contains("[y/N]") {
            assert!(
                screen.contains(session) && screen.contains("worker.0"),
                "{screen}"
            );
            return (rc, screen);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("confirmation prompt did not appear");
}

fn wait_rc(rc: &Path) -> String {
    let deadline = Instant::now() + PANE_WAIT;
    while Instant::now() < deadline {
        if let Ok(code) = std::fs::read_to_string(rc)
            && !code.trim().is_empty()
        {
            return code.trim().to_owned();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("runner did not finish");
}

#[test]
fn drop_owed_ask_refuses_nontty_even_with_y_and_closes_on_terminal_y() {
    let rig = SessRig::new("drop-owed");
    let colead_pane = rig.plant_pair("dropowed");
    let lead_pane = rig.slot_pane("dropowed", "main");
    rig.declare_as("dropowed", &colead_pane, &["done", "finished"]);
    let meta = rig.meta("dropowed");
    let sid = meta
        .lines()
        .find_map(|l| l.strip_prefix("session_id="))
        .expect("session_id");
    let dir = rig.dir("dropowed");
    let mut journal = rig.events_raw("dropowed");
    let req_id = "ae-20261221T090000Z-deadbeef";
    let _ = writeln!(
        journal,
        r#"{{"ts":"2026-12-21T09:00:00Z","actor":"lead","action":"ask","target":"colead","ref":"{req_id}","actor_slot":"main","actor_session":"dropowed","actor_session_id":"{sid}","target_slot":"worker.0","target_session":"dropowed","target_session_id":"{sid}","summary":"owed reply before drop"}}"#
    );
    std::fs::write(dir.join("events.jsonl"), &journal).expect("write ask");
    let tmux = format!("{},1,0", rig.sock.display());
    let assert_owed_unchanged = || {
        assert!(rig.pane_alive(&colead_pane));
        assert_eq!(rig.meta("dropowed"), meta);
        assert_eq!(rig.events_raw("dropowed"), journal);
        let (rc, out, _) = rig.run_with_caller_env(
            &["@dropowed", "requests", "all"],
            Some(&tmux),
            Some(&lead_pane),
            Some("dropowed"),
        );
        assert_eq!(rc, Some(0));
        assert!(
            out.lines()
                .any(|l| l.starts_with("pending ") && l.contains("ask") && l.contains(req_id)),
            "{out}"
        );
    };
    assert_owed_unchanged();

    for args in [
        &["dropowed", "--solo", "--no-attach"][..],
        &["dropowed", "--solo", "-y", "--no-attach"][..],
    ] {
        let (code, _, err) = rig.run(args);
        assert_ne!(code, Some(0), "{args:?}");
        assert!(err.contains("Nothing was dropped."), "{args:?}: {err}");
        assert_owed_unchanged();
    }

    let (rc_n, prompt) = spawn_solo_in_runner(&rig, "dropowed", "owed-no");
    assert!(
        prompt.contains(req_id) && prompt.contains("lead"),
        "{prompt}"
    );
    assert!(
        rig.tmux(&["send-keys", "-t", "=runner:0.0", "n", "Enter"])
            .0
    );
    assert_ne!(wait_rc(&rc_n), "0");
    assert_owed_unchanged();

    let (rc_y, _) = spawn_solo_in_runner(&rig, "dropowed", "owed-yes");
    assert!(
        rig.tmux(&["send-keys", "-t", "=runner:0.0", "y", "Enter"])
            .0
    );
    assert_eq!(wait_rc(&rc_y), "0");
    assert!(!rig.pane_alive(&colead_pane));
    assert!(!rig.meta("dropowed").contains("seat.worker.0="));

    let closures: Vec<Event> = rig
        .events("dropowed")
        .into_iter()
        .filter(|e| e.action == "retire-request")
        .collect();
    assert_eq!(closures.len(), 1, "{closures:?}");
    assert_eq!(closures[0].reference.as_deref(), Some(req_id));
    assert_eq!(
        closures[0].target_slot,
        RoutingMember::Value("worker.0".to_owned())
    );
    assert!(
        closures[0]
            .summary
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    );
    let (_, after_rq, _) = rig.run_with_caller_env(
        &["@dropowed", "requests", "all"],
        Some(&tmux),
        Some(&lead_pane),
        Some("dropowed"),
    );
    assert!(
        after_rq
            .lines()
            .any(|l| l.starts_with("retired ") && l.contains(req_id)),
        "{after_rq}"
    );
}

fn is_owed_terminal_refusal(text: &str, req_id: &str) -> bool {
    let lower = text.to_lowercase();
    text.contains(req_id)
        && (lower.contains("owes tracked replies") || lower.contains("owed"))
        && (lower.contains("no terminal")
            || lower.contains("confirm")
            || lower.contains("nothing was dropped."))
}

fn run_inside_client_drop(
    rig: &SessRig,
    session: &str,
    ctrl: &str,
    colead_pane: &str,
    lead_pane: &str,
    req_id: &str,
) {
    let tmux = format!("{},1,0", rig.sock.display());
    let tmux_ref = tmux.as_str();
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let wait = scope.spawn(move || {
            let res = rig.run_with_caller_env(
                &[session, "--solo", "-y", "--no-attach"],
                Some(tmux_ref),
                Some(lead_pane),
                Some(session),
            );
            let _ = tx.send(res.clone());
            res
        });
        let until = Instant::now() + PANE_WAIT;
        let (mut saw_prompt, mut early_refused, mut msg_base) = (false, false, 0usize);
        while Instant::now() < until {
            let (_, s) = rig.tmux(&["capture-pane", "-p", "-t", ctrl]);
            if s.contains("(y/n)") || s.contains("[y/N]") {
                assert!(rig.pane_alive(colead_pane), "killed before client y");
                let (_, base_msgs) = rig.tmux(&["show-messages"]);
                msg_base = base_msgs.lines().count();
                assert!(rig.tmux(&["send-keys", "-t", ctrl, "y"]).0);
                saw_prompt = true;
                break;
            }
            if let Ok((code, _, err)) = rx.try_recv()
                && code != Some(0)
            {
                assert!(
                    is_owed_terminal_refusal(&err, req_id),
                    "preflight owed refusal missing marker/id ({req_id}): {err}"
                );
                early_refused = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_prompt || early_refused, "neither prompt nor refusal");
        let _ = wait.join().expect("join");
        if saw_prompt {
            let outcome_until = Instant::now() + PANE_WAIT;
            let mut saw_refusal = false;
            while Instant::now() < outcome_until {
                let (_, cap) = rig.tmux(&["capture-pane", "-p", "-t", ctrl]);
                let (_, msgs) = rig.tmux(&["show-messages"]);
                let fresh_msgs: String = msgs.lines().skip(msg_base).collect::<Vec<_>>().join("\n");
                let fresh = format!("{cap}\n{fresh_msgs}");
                if !cap.contains("(y/n)")
                    && !cap.contains("[y/N]")
                    && is_owed_terminal_refusal(&fresh, req_id)
                {
                    saw_refusal = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(
                saw_refusal,
                "detached continuation never showed owed-terminal refusal with {req_id}"
            );
        }
    });
}

#[test]
fn drop_owed_inside_attached_client_with_y_still_refuses() {
    let rig = SessRig::new("drop-sq-in");
    let colead_pane = rig.plant_pair("squire");
    let lead_pane = rig.slot_pane("squire", "main");
    rig.declare_as("squire", &colead_pane, &["done", "finished"]);
    let meta = rig.meta("squire");
    let sid = meta
        .lines()
        .find_map(|l| l.strip_prefix("session_id="))
        .expect("session_id");
    let req_id = "ae-20261221T090500Z-cafe1234";
    let mut journal = rig.events_raw("squire");
    let _ = writeln!(
        journal,
        r#"{{"ts":"2026-12-21T09:05:00Z","actor":"lead","action":"ask","target":"colead","ref":"{req_id}","actor_slot":"main","actor_session":"squire","actor_session_id":"{sid}","target_slot":"worker.0","target_session":"squire","target_session_id":"{sid}","summary":"pending item"}}"#
    );
    std::fs::write(rig.dir("squire").join("events.jsonl"), &journal).expect("write ask");
    let ctrl = rig.attach_client("squire", "viewer-sq");
    let tmux = format!("{},1,0", rig.sock.display());

    run_inside_client_drop(&rig, "squire", &ctrl, &colead_pane, &lead_pane, req_id);
    assert!(rig.pane_alive(&colead_pane));
    assert_eq!(rig.meta("squire"), meta);
    assert_eq!(rig.events_raw("squire"), journal);
    let (rc, rq_out, _) = rig.run_with_caller_env(
        &["@squire", "requests", "all"],
        Some(&tmux),
        Some(&lead_pane),
        Some("squire"),
    );
    assert_eq!(rc, Some(0));
    assert!(
        rq_out
            .lines()
            .any(|l| l.starts_with("pending ") && l.contains("ask") && l.contains(req_id)),
        "{rq_out}"
    );
}

#[test]
fn drop_terminal_confirmation_busy_decline_and_stale_fence() {
    let rig = SessRig::new("drop-confirm");
    let colead_pane = rig.plant_pair("dropconf");
    rig.declare_as("dropconf", &colead_pane, &["working", "busy"]);
    rig.set_colead_frame(true, false, false);

    let before = rig.meta("dropconf");
    let (rc_no, _) = spawn_solo_in_runner(&rig, "dropconf", "decline");
    assert!(
        rig.tmux(&["send-keys", "-t", "=runner:0.0", "n", "Enter"])
            .0
    );
    assert_ne!(wait_rc(&rc_no), "0");
    assert!(rig.pane_alive(&colead_pane));
    assert_eq!(rig.meta("dropconf"), before);

    let (rc_stale, _) = spawn_solo_in_runner(&rig, "dropconf", "stale");
    let mut mutated = String::new();
    for line in before.lines() {
        if line.starts_with("launch_id.worker.0=") {
            let _ = writeln!(mutated, "launch_id.worker.0=tok-replaced");
        } else {
            let _ = writeln!(mutated, "{line}");
        }
    }
    std::fs::write(rig.dir("dropconf").join("meta"), &mutated).expect("replace launch id");
    assert!(
        rig.tmux(&["send-keys", "-t", "=runner:0.0", "y", "Enter"])
            .0
    );
    assert_ne!(wait_rc(&rc_stale), "0");
    assert!(rig.pane_alive(&colead_pane));
    assert_eq!(rig.meta("dropconf"), mutated);

    std::fs::write(rig.dir("dropconf").join("meta"), &before).expect("restore launch id");
    let (rc_yes, _) = spawn_solo_in_runner(&rig, "dropconf", "accept");
    assert!(
        rig.tmux(&["send-keys", "-t", "=runner:0.0", "y", "Enter"])
            .0
    );
    assert_eq!(wait_rc(&rc_yes), "0");
    assert!(!rig.pane_alive(&colead_pane));
    assert!(!rig.meta("dropconf").contains("seat.worker.0="));
}

#[test]
fn drop_refuses_ineligible_rosters_non_vacuously() {
    for (layout, name) in [("vertical", "salpha"), ("horizontal", "sbeta")] {
        let rig = SessRig::new(&format!("drop-{layout}"));
        std::fs::write(
            &rig.config,
            format!(
                "[profiles]\nidle = \"sleep 600\"\n\
                 [roster]\nlead = idle\ncolead = idle\n\
                 [workspace]\nmain = lead\nworkers = colead\nlayout = {layout}\nwatchdog = false\nchat = off\n"
            ),
        )
        .expect("layout cfg");
        let (code, _, err) = rig.run(&["--local", name, "--no-attach"]);
        assert_eq!(code, Some(0), "{layout}: {err}");
        let w0 = rig.slot_pane(name, "worker.0");
        let before = rig.meta(name);
        let (code, _, err) = rig.run(&[name, "--solo", "-y", "--no-attach"]);
        assert_ne!(code, Some(0), "{layout}");
        assert!(
            (err.contains(layout) || err.contains("lead-pair"))
                && !err.contains("applies to a first launch"),
            "{layout}: {err}"
        );
        assert!(rig.pane_alive(&w0));
        assert_eq!(rig.meta(name), before);
    }

    let extra = SessRig::new("drop-extra-w1");
    std::fs::write(
        &extra.config,
        "[profiles]\nidle = \"sleep 600\"\n\
         [roster]\nlead = idle\ncolead = idle\nbuilder = idle\n\
         [workspace]\nmain = lead\nworkers = colead, builder\nlayout = lead-pair\nwatchdog = false\nchat = off\n",
    )
    .expect("extra worker cfg");
    let (code, _, err) = extra.run(&["--local", "extraw", "--no-attach"]);
    assert_eq!(code, Some(0), "{err}");
    let ew0 = extra.slot_pane("extraw", "worker.0");
    let ew1 = extra.slot_pane("extraw", "worker.1");
    let before_ex = extra.meta("extraw");
    let (code, _, err) = extra.run(&["extraw", "--solo", "-y", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(err.contains("builder") || err.contains("worker.1"), "{err}");
    assert!(extra.pane_alive(&ew0) && extra.pane_alive(&ew1));
    assert_eq!(extra.meta("extraw"), before_ex);

    let bad = SessRig::new("drop-malformed");
    let b0 = bad.plant_pair("dropbad");
    bad.declare_as("dropbad", &b0, &["done", "finished"]);
    let solo_w0 = bad
        .meta("dropbad")
        .replace("layout=lead-pair\n", "layout=lead-solo\n");
    std::fs::write(bad.dir("dropbad").join("meta"), &solo_w0).expect("solo layout with w0");
    let (code, _, _) = bad.run(&["dropbad", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(bad.pane_alive(&b0));
    assert_eq!(bad.meta("dropbad"), solo_w0);

    let corrupt = bad
        .meta("dropbad")
        .replace("layout=lead-solo\n", "layout=lead-pair\n")
        + "broken_meta_line\n";
    std::fs::write(bad.dir("dropbad").join("meta"), &corrupt).expect("corrupt single-pair");
    let (code, _, _) = bad.run(&["dropbad", "--solo", "--no-attach"]);
    assert_ne!(code, Some(0));
    assert!(bad.pane_alive(&b0));
    assert_eq!(bad.meta("dropbad"), corrupt);
}

#[test]
fn drop_preserves_spawned_seats_including_spawned_colead() {
    let solo = SessRig::new("solo-sp-colead");
    solo.install_fakes();
    let sp_cmd = solo.spawn_claude_cmd();
    std::fs::write(
        &solo.config,
        format!(
            "[profiles]\nidle = \"sleep 600\"\nsp = \"{sp_cmd}\"\n\
             [roster]\nlead = idle\n\
             [workspace]\nmain = lead\nlayout = lead-solo\nwatchdog = false\nchat = off\n"
        ),
    )
    .expect("solo sp cfg");
    let (code, _, err) = solo.run(&["--local", "spcolead", "--no-attach"]);
    assert_eq!(code, Some(0), "{err}");
    let lead_p = solo.slot_pane("spcolead", "main");
    let tmux = format!("{},1,0", solo.sock.display());
    let (sc, _, serr) = solo.run_with_caller_env(
        &[
            "@spcolead",
            "spawn",
            "colead",
            "--using",
            "sp",
            "--",
            "task",
        ],
        Some(&tmux),
        Some(&lead_p),
        Some("spcolead"),
    );
    assert_eq!(sc, Some(0), "{serr}");
    assert!(
        std::fs::read_to_string(solo.frames.join("sp.received"))
            .unwrap_or_default()
            .contains("task")
    );
    let sp0 = solo.slot_pane("spcolead", "spawned.0");
    assert!(solo.meta("spcolead").contains("seat.spawned.0=colead\n"));
    let (dc, _, derr) = solo.run(&["spcolead", "--solo", "--no-attach"]);
    assert_eq!(dc, Some(0), "{derr}");
    assert!(solo.pane_alive(&sp0));
    assert!(solo.meta("spcolead").contains("seat.spawned.0=colead\n"));

    let pair = SessRig::new("pair-keep-sp");
    let co_p = pair.plant_pair("keepwork");
    let p_lead = pair.slot_pane("keepwork", "main");
    pair.declare_as("keepwork", &co_p, &["done", "finished"]);
    let p_tmux = format!("{},1,0", pair.sock.display());
    let (sc, _, serr) = pair.run_with_caller_env(
        &[
            "@keepwork",
            "spawn",
            "worker",
            "--using",
            "sp",
            "--",
            "task",
        ],
        Some(&p_tmux),
        Some(&p_lead),
        Some("keepwork"),
    );
    assert_eq!(sc, Some(0), "{serr}");
    assert!(
        std::fs::read_to_string(pair.frames.join("sp.received"))
            .unwrap_or_default()
            .contains("task")
    );
    let w_sp0 = pair.slot_pane("keepwork", "spawned.0");
    let (dc, out, derr) = pair.run(&["keepwork", "--solo", "--no-attach"]);
    assert_eq!(dc, Some(0), "{out}\n{derr}");
    assert!(!pair.pane_alive(&co_p));
    assert!(pair.pane_alive(&w_sp0));
    let meta = pair.meta("keepwork");
    assert!(!meta.contains("seat.worker.0="), "{meta}");
    assert!(meta.contains("seat.spawned.0=worker\n"), "{meta}");
}

#[test]
fn drop_stopped_pair_and_idempotent_rerun_and_crash_retry() {
    let rig = SessRig::new("drop-stopped");
    rig.plant_pair("dropstop");
    assert!(rig.tmux(&["kill-session", "-t", "=dropstop"]).0);
    assert!(rig.panes("dropstop").is_empty());
    let (code, out, err) = rig.run(&["dropstop", "--solo", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let after_stop_drop = rig.meta("dropstop");
    assert!(
        !after_stop_drop.contains("seat.worker.0="),
        "{after_stop_drop}"
    );
    assert!(after_stop_drop.contains("layout=lead-pair\n"));
    let seat_panes: Vec<_> = rig
        .panes("dropstop")
        .into_iter()
        .filter(|(_, slot, _, _)| !slot.is_empty())
        .collect();
    assert_eq!(seat_panes.len(), 1, "{seat_panes:?}");
    assert_eq!(seat_panes[0].1, "main");
    assert!(
        rig.events_raw("dropstop")
            .lines()
            .any(|l| l.contains("\"action\":\"retire\"") && l.contains("colead dropped"))
    );

    let (code, out, err) = rig.run(&["dropstop", "--solo", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        rig.events("dropstop")
            .iter()
            .filter(|e| e.action == "retire")
            .count(),
        1
    );

    let crash_rig = SessRig::new("drop-crash-retry");
    let c_pane = crash_rig.plant_pair("dropcrash");
    crash_rig.declare_as("dropcrash", &c_pane, &["done", "finished"]);
    assert!(crash_rig.tmux(&["kill-pane", "-t", &c_pane]).0);
    let (code, out, err) = crash_rig.run(&["dropcrash", "--solo", "--no-attach"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!crash_rig.meta("dropcrash").contains("seat.worker.0="));
    assert!(
        crash_rig
            .events_raw("dropcrash")
            .lines()
            .any(|l| l.contains("\"action\":\"retire\"") && l.contains("colead dropped"))
    );
}

#[test]
fn first_launch_solo_stays_agent_usable_and_bound_resume_omits_solo_and_help_keeps_line() {
    let rig = SessRig::new("agent-first-solo");
    let pane = rig.plant_pair("hostpair");
    let tmux = format!("{},1,0", rig.sock.display());
    let (ok, shell_pane) = rig.tmux(&[
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        "hostshell",
        "exec sleep 600",
    ]);
    assert!(ok);
    let shell_pane = shell_pane.trim().to_owned();
    let (code, out, err) = rig.run_with_caller_env(
        &["--local", "agentsolo", "--solo", "--no-attach"],
        Some(&tmux),
        Some(&shell_pane),
        None,
    );
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!rig.meta("agentsolo").contains("seat.worker.0="));

    let host_before = rig.meta("hostpair");
    let (drop_code, _, drop_err) = rig.run_with_caller_env(
        &["hostpair", "--solo", "--no-attach"],
        Some(&tmux),
        Some(&pane),
        Some("hostpair"),
    );
    assert_ne!(drop_code, Some(0));
    assert!(
        drop_err.contains("attached")
            || drop_err.contains("confirm")
            || drop_err.contains("Nothing was dropped."),
        "{drop_err}"
    );
    assert!(
        !drop_err.contains("applies to a first launch"),
        "{drop_err}"
    );
    assert!(rig.pane_alive(&pane));
    assert_eq!(rig.meta("hostpair"), host_before);

    let bound_with_solo: Vec<String> = [
        "s",
        "--resume",
        "--no-attach",
        "--solo",
        "--expect-uuid",
        "0199c0de-1111-4111-8111-111111111111",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert!(!is_bound_resume(&bound_with_solo));
    assert!(HELP.contains("  ae <name> --solo       lead only, no colead"));
}
