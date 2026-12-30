//! The first turn of a launch reads the agent's life where a spawn brief does:
//! right before the paste, right before each Enter and once at the result, on a
//! Codex resume and on the seed of another tool. The shim ends the fake at the
//! named moment and waits for the shell; it never hands that shell a byte.
//! For the retry it keeps the first Enter from the fake, so the box still
//! holds the draft, and ends the fake on the read that asks for another.

#![allow(
    clippy::expect_used,
    reason = "fixture setup failures name the missing fact"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Rig;
use crate::codexfake::{self, Plan};

const DEATH_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(time sleep);

my ($tmux, $dir, $pane, $fake, $moment) =
    ('__REAL__', '__DIR__', '__PANE__', '__FAKE__', '__MOMENT__');
my @args = @ARGV;
my @server;
while (@args && $args[0] =~ /\A-/) {
    my $option = shift @args;
    push @server, $option;
    push @server, shift @args if $option =~ /\A-[SLf]\z/;
}
my $cmd = $args[0] // '';

sub capture {
    open my $read, '-|', $tmux, @server, @_ or die "tmux: $!";
    local $/;
    my $out = <$read> // '';
    close $read or die "tmux @_: $?";
    return $out;
}
sub forward {
    system {$tmux} $tmux, @ARGV;
    die "tmux @ARGV: $?" if $?;
}
sub slurp {
    open my $fh, '<:raw', "$dir/$_[0]" or return '';
    local $/;
    return <$fh> // '';
}
sub put {
    my ($name, $data, $mode) = @_;
    open my $fh, $mode // '>', "$dir/$name" or die "$name: $!";
    print {$fh} $data;
    close $fh or die "$name: $!";
}
sub note { put('lastread.trace', "$_[0]\n", '>>'); }
sub await {
    my ($what, $ready) = @_;
    my $limit = time() + 15;
    until ($ready->()) {
        die "never witnessed $what" if time() > $limit;
        sleep(0.02);
    }
}
sub shell {
    my $now = capture('display-message', '-p', '-t', $pane, '#{pane_current_command}');
    chomp $now;
    return $now =~ m{(?:\A|/)-?(?:bash|zsh|fish|sh|dash)\z};
}
sub lose {
    put('__EXIT__', '');
    await('the returning shell', \&shell);
    unlink "$dir/__EXIT__" or die "exit file: $!";
    note('gone');
}
sub flag {
    for my $i (0 .. $#args - 1) {
        return $args[$i + 1] if $args[$i] eq $_[0];
    }
    return '';
}
sub unix_lines {
    my ($text) = @_;
    $text =~ s/\r\n?/\n/g;
    return $text;
}
sub box_empty {
    index(capture('capture-pane', '-p', '-t', $pane), 'Ask Codex to do anything') != -1;
}

if ($cmd eq 'capture-pane' && $moment eq 'retry' && flag('-t') eq $pane
        && -e "$dir/lastread.swallowed" && !-e "$dir/lastread.read") {
    my $screen = capture(@args);
    put('lastread.read', '');
    note('retry capture');
    lose();
    print $screen;
    exit 0;
}
if ($cmd eq 'load-buffer' && !-e "$dir/lastread.armed" && grep { /\Aae-launch-/ } @args) {
    forward();
    put('lastread.armed', '');
    lose() if $moment eq 'paste';
    exit 0;
}
if (-e "$dir/lastread.armed" && flag('-t') eq $pane) {
    if ($cmd eq 'paste-buffer') {
        if (shell()) { note('paste into a shell'); exit 1; }
        my $text = unix_lines(capture('save-buffer', '-b', flag('-b'), '-'));
        forward();
        await('the paste at the live agent', sub {
            $fake eq 'codex'
                ? slurp('codex.log') =~ / paste / && !box_empty()
                : index(unix_lines(slurp('received')), $text) != -1
        });
        put('lastread.pasted', length slurp('received'));
        if ($moment eq 'retry' && $fake eq 'claude') {
            put('__DRAFT__', '');
            await('the draft in the box', sub {
                index(capture('capture-pane', '-p', '-t', $pane), 'half a sentence') != -1;
            });
        }
        lose() if $moment eq 'enter';
        exit 0;
    }
    if ($cmd eq 'send-keys' && !grep { $_ eq '-X' } @args) {
        my $key = $args[-1];
        if (shell()) { note("$key into a shell"); exit 1; }
        note('enter at the live agent') if $key eq 'Enter' && $moment eq 'unreadable';
        if ($key eq 'Enter' && $moment eq 'retry' && !-e "$dir/lastread.swallowed") {
            put('lastread.swallowed', '');
            note('swallowed enter');
            exit 0;
        }
        if ($key eq 'Enter' && $moment eq 'result') {
            my $before = slurp('lastread.pasted');
            forward();
            await('the Enter at the live agent', sub {
                return -e "$dir/codex.turn" && box_empty() if $fake eq 'codex';
                my $got = slurp('received');
                length($got) > $before && $got =~ /\r\z/;
            });
            lose();
            exit 0;
        }
    }
    if ($cmd eq 'display-message' && $moment eq 'unreadable' && -e "$dir/lastread.pasted"
            && index($args[-1], '#{pane_pid}') != -1
            && index($args[-1], '#{pane_current_command}') != -1) {
        note('unreadable probe');
        exit 1;
    }
}
exec {$tmux} $tmux, @ARGV;
die "tmux: $!";
"#;

#[derive(Clone, Copy)]
enum Moment {
    /// After the buffer load, before the paste.
    Paste,
    /// After the agent took the paste, before the Enter.
    Enter,
    /// After the agent took the Enter, before the result.
    Result,
    /// The agent lives, but no read after the paste can tell.
    Unreadable,
    /// The first Enter is lost; the agent ends before the retry.
    Retry,
}

impl Moment {
    const fn word(self) -> &'static str {
        match self {
            Self::Paste => "paste",
            Self::Enter => "enter",
            Self::Result => "result",
            Self::Unreadable => "unreadable",
            Self::Retry => "retry",
        }
    }
}

/// The directory to put first on `PATH`.
fn death_shim(rig: &Rig, pane: &str, fake: &str, moment: Moment) -> PathBuf {
    let path = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&path)
        .map(|entry| entry.join("tmux"))
        .find(|file| file.is_file())
        .expect("the real tmux");
    let bin = rig.scratch.join("lastread-bin");
    std::fs::create_dir(&bin).expect("a shim directory");
    let shim = bin.join("tmux");
    let script = DEATH_TMUX
        .replace("__REAL__", &real.display().to_string())
        .replace("__DIR__", &rig.scratch.display().to_string())
        .replace("__PANE__", pane)
        .replace("__FAKE__", fake)
        .replace("__MOMENT__", moment.word());
    std::fs::write(&shim, script).expect("the shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .expect("an executable shim");
    crate::warm::script(&shim);
    bin
}

struct Launch {
    rig: Rig,
    code: Option<i32>,
    out: String,
    err: String,
    trace: String,
}

fn run(rig: Rig, bin: &Path, args: &[&str]) -> Launch {
    let out = crate::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), crate::cli::shadowed_path()),
        )
        .env_remove("AE_SENDER_OVERRIDE")
        .args(args)
        .output()
        .expect("the ae binary runs");
    let trace = std::fs::read_to_string(rig.scratch.join("lastread.trace")).unwrap_or_default();
    Launch {
        code: out.status.code(),
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
        trace,
        rig,
    }
}

/// A dead codex seat started again: its first turn is pasted.
fn resumed_codex(tag: &str, moment: Moment) -> Launch {
    let rig = Rig::new(tag);
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "codex");
    rig.kill_tools(&pane);
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "200", "-y", "50"])
            .0
    );
    codexfake::install(
        &rig.scratch.join("codex.pl"),
        &rig.scratch,
        Plan {
            late: Duration::ZERO,
            ..Plan::KNOWN
        },
    );
    let bin = death_shim(&rig, &pane, "codex", moment);
    let dir = rig.dir.display().to_string();
    run(rig, &bin, &["_relaunch", &dir, "w1"])
}

/// A dead seat moved to another tool: the seed is its first turn. Only the
/// claude fake can draw a draft that stays in its box.
fn seeded(tag: &str, tool: &str, moment: Moment) -> Launch {
    let rig = Rig::new(tag);
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);
    let bin = death_shim(&rig, &pane, tool, moment);
    let session = rig.session.clone();
    let profile = format!("fake-{tool}");
    run(
        rig,
        &bin,
        &["reseat", &session, "scout", "--using", &profile],
    )
}

impl Launch {
    fn diagnostic(&self) -> String {
        format!(
            "trace: {:?}\nstdout: {}\nstderr: {}",
            self.trace, self.out, self.err
        )
    }

    /// The command fails, calls no turn submitted and keeps the text.
    fn assert_reports_the_failure(&self, slot: &str) {
        let diagnostic = self.diagnostic();
        assert_eq!(self.code, Some(1), "{diagnostic}");
        let said = format!("{}{}", self.out, self.err);
        for claim in ["seed submitted", "turn submitted"] {
            assert!(!said.contains(claim), "{claim}: {diagnostic}");
        }
        assert!(
            self.rig
                .dir
                .join(format!("undelivered.launch-{slot}.txt"))
                .is_file(),
            "the text is kept: {diagnostic}"
        );
    }

    /// The lines ae prints for the turn itself, the Codex suffix included.
    fn assert_sends_a_person_to_the_pane(&self) {
        let said = self
            .err
            .lines()
            .filter(|line| line.starts_with("ae:"))
            .collect::<Vec<_>>()
            .join("\n");
        crate::support::assert_sends_a_person_to_the_pane(&said, &self.diagnostic());
    }
}

/// `gone` alone: the fake ended at the moment, and no paste or key was tried
/// on the shell after it.
const GONE: &str = "gone\n";

/// The retry boundary was reached and no second key followed.
const NO_RETRY: &str = "swallowed enter\nretry capture\ngone\n";

#[test]
fn lastread_a_codex_resume_dead_before_its_retry_gets_no_second_enter() {
    let launch = resumed_codex("lcretry", Moment::Retry);
    assert_eq!(launch.trace, NO_RETRY, "{}", launch.diagnostic());
    assert_eq!(codexfake::taken(&launch.rig.scratch), ["paste ready"]);
    launch.assert_reports_the_failure("worker.1");
    launch.assert_sends_a_person_to_the_pane();
}

#[test]
fn lastread_a_seed_dead_before_its_retry_gets_no_second_enter() {
    let launch = seeded("loretry", "claude", Moment::Retry);
    assert_eq!(launch.trace, NO_RETRY, "{}", launch.diagnostic());
    launch.assert_reports_the_failure("spawned.0");
    launch.assert_sends_a_person_to_the_pane();
}

#[test]
fn lastread_a_codex_resume_dead_before_its_paste_gets_no_byte() {
    let launch = resumed_codex("lcpaste", Moment::Paste);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    assert!(codexfake::taken(&launch.rig.scratch).is_empty());
    launch.assert_reports_the_failure("worker.1");
}

#[test]
fn lastread_a_codex_resume_dead_before_its_enter_gets_no_enter() {
    let launch = resumed_codex("lcenter", Moment::Enter);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    assert_eq!(codexfake::taken(&launch.rig.scratch), ["paste ready"]);
    launch.assert_reports_the_failure("worker.1");
    launch.assert_sends_a_person_to_the_pane();
}

/// The stale frame of the dead pane reads as a taken turn.
#[test]
fn lastread_a_codex_resume_dead_during_its_enter_is_not_submitted() {
    let launch = resumed_codex("lcresult", Moment::Result);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    assert_eq!(
        codexfake::taken(&launch.rig.scratch),
        ["paste ready", "enter ready draft", "turn sent"]
    );
    launch.assert_reports_the_failure("worker.1");
    launch.assert_sends_a_person_to_the_pane();
}

/// A launch is stricter than an ordinary send: the agent must be proven alive.
#[test]
fn lastread_a_codex_resume_with_an_unreadable_pane_gets_no_enter() {
    let launch = resumed_codex("lcblind", Moment::Unreadable);
    let diagnostic = launch.diagnostic();
    assert!(launch.trace.contains("unreadable probe"), "{diagnostic}");
    assert!(
        !launch.trace.contains("enter at the live agent"),
        "{diagnostic}"
    );
    assert_eq!(
        codexfake::taken(&launch.rig.scratch),
        ["paste ready"],
        "{diagnostic}"
    );
    launch.assert_reports_the_failure("worker.1");
}

#[test]
fn lastread_a_seed_dead_before_its_paste_gets_no_byte() {
    let launch = seeded("lopaste", "opencode", Moment::Paste);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    assert!(
        !launch.rig.received().contains("successor instructions"),
        "{}",
        launch.diagnostic()
    );
    launch.assert_reports_the_failure("spawned.0");
}

#[test]
fn lastread_a_seed_dead_before_its_enter_gets_no_enter() {
    let launch = seeded("loenter", "opencode", Moment::Enter);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    launch.assert_reports_the_failure("spawned.0");
    launch.assert_sends_a_person_to_the_pane();
}

#[test]
fn lastread_a_seed_dead_during_its_enter_is_not_submitted() {
    let launch = seeded("loresult", "opencode", Moment::Result);
    assert_eq!(launch.trace, GONE, "{}", launch.diagnostic());
    launch.assert_reports_the_failure("spawned.0");
    launch.assert_sends_a_person_to_the_pane();
}

#[test]
fn lastread_a_seed_with_an_unreadable_pane_gets_no_enter() {
    let launch = seeded("loblind", "opencode", Moment::Unreadable);
    let diagnostic = launch.diagnostic();
    assert!(launch.trace.contains("unreadable probe"), "{diagnostic}");
    assert!(
        !launch.trace.contains("enter at the live agent"),
        "{diagnostic}"
    );
    launch.assert_reports_the_failure("spawned.0");
}

/// A dead seat moved to Codex, its ready and its search screen from one recorded
/// session. If `open`, a person opens the history search while ae loads the seed
/// and leaves it open. The fake's second screen keeps a paste out of the box, as
/// the search does.
fn searched(tag: &str, open: bool) -> Launch {
    let idle = include_str!("../../fixtures/own-enter/codex-search-closed.esc");
    // Cut at its query, the recorded search is the screen before any paste.
    let (search, _) = include_str!("../../fixtures/own-enter/codex-search.esc")
        .split_once("\u{1b}[38;5;6m")
        .unwrap_or_default();
    assert!(search.ends_with("reverse-i-search: \u{1b}[0m"), "setup");
    let rig = Rig::new(tag);
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);
    let sized = rig.tmux(&["resize-window", "-t", &pane, "-x", "120", "-y", "40"]);
    assert!(sized.0, "setup: the recorded size: {}", sized.1);
    let (question, bin) = if open {
        let bin = codexfake::ask_before_paste(&rig.scratch);
        (codexfake::Question::OnAsk, bin)
    } else {
        (codexfake::Question::Never, rig.scratch.join("no-shim"))
    };
    let plan = Plan {
        question,
        starting: Duration::ZERO,
        ..Plan::KNOWN
    };
    codexfake::install(&rig.scratch.join("codex.pl"), &rig.scratch, plan);
    for (name, screen) in [("codex.ready", idle), ("codex.question", search)] {
        let written = std::fs::write(rig.scratch.join(name), screen);
        assert!(written.is_ok(), "setup: {name}: {written:?}");
    }
    let session = rig.session.clone();
    let args = ["reseat", &session, "scout", "--using", "fake-codex"];
    run(rig, &bin, &args)
}

/// The box above an open search stays empty, but the search would take the seed.
/// Nothing closes it here: ae waits out its limit and gives it no byte even then.
#[test]
fn lastread_an_open_codex_history_search_gets_no_byte_of_the_seed() {
    let began = std::time::Instant::now();
    let launch = searched("losearch", true);
    let waited = began.elapsed();
    let diagnostic = launch.diagnostic();
    let screen = std::fs::read_to_string(launch.rig.scratch.join("codex.state"));
    let stood = screen.is_ok_and(|now| now == "question") && !launch.err.contains("(Load)");
    assert!(stood, "setup: the search was not open: {diagnostic}");
    let taken = codexfake::taken(&launch.rig.scratch);
    assert!(taken.is_empty(), "the search took {taken:?}: {diagnostic}");
    assert!(waited.as_secs() >= 30, "waited {waited:?}: {diagnostic}");
    launch.assert_reports_the_failure("spawned.0");
}

/// The same session with the search closed: the seed goes in once and is sent.
#[test]
fn lastread_a_closed_codex_history_search_takes_the_seed_once() {
    let launch = searched("loclosed", false);
    assert_eq!(launch.code, Some(0), "{}", launch.diagnostic());
    assert_eq!(
        codexfake::taken(&launch.rig.scratch),
        ["paste ready", "enter ready draft", "turn sent"]
    );
}
