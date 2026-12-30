//! Frozen acceptance of the peer restart: `ae orchestrator --restart --reason
//! '<why>' [--interrupt] [--new-conversation]` from the lead pair of any session.
//!
//! Every test runs the public binary on a private tmux server, as the owner's
//! restart spec does. Two things are fixtures. A `tmux` shim on `PATH` makes one
//! tmux session older than it is, in every format that names its creation time,
//! and can hold, fail or crash the caller at a kill or a creation, or hold it right
//! behind the key that starts the line of a pane. ae's own files
//! get older by rewriting the times they hold. Neither supplies a verdict.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state, shell and tmux effects"
)]

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, Runner, ae, helper, helper_by_name};
use super::relay_chat_spec::{Out, wait_for, words};
use ae::events::Event;
use ae::telegram::{
    Echoes,
    bridge::SharedChat,
    inbound::{Origin, Submit, Submitted},
    routing::Target,
};
use ae::time::Timestamp;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

pub(super) const ROLE: &str = "orchestrator";
const WHY: &str = "the seat hangs at an unknown dialog";
const OTHER_WHY: &str = "no answer to three deliveries";
/// A conversation that ae never recorded.
const ELSEWHERE: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
/// A question of the vendor, as the real tool draws it at a start.
pub(super) const QUESTION: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");
/// A running turn of Claude and of Codex, and an idle Claude with a shell in the
/// background, as the real tools draw them. [`turning`] lets the turns go on.
pub(super) const TURN: &str =
    include_str!("../fixtures/harness-state/unknownframe/A-B-busy-fullscreen-2.1.353-80x23.txt");
const CODEX_TURN: &str = include_str!("../fixtures/harness-state/codex-busy-280x40.txt");
pub(super) const SHELL: &str =
    include_str!("../fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc");
/// The words that prove on a captured screen that its last rows are drawn.
const TURN_ROW: &str = "(shift+tab to cycle) · esc to interrupt";
const CODEX_ROW: &str = "gpt-5.6-sol xhigh · ~/projects/workspace/ae";
pub(super) const SHELL_ROW: &str = "bypass permissions on · 1 shell · ↓ to manage";
/// The start of a journal row that no reader can parse.
const DAMAGED: &str = "{\"ts\":\"damaged";

/// A start that is old enough for a peer restart, with a wide margin.
pub(super) const OLD: i64 = 600;
/// Just over the three minutes that a young start or an unfinished claim blocks.
const EXPIRED: i64 = 185;
/// A time this close to now was written by the running test.
const NEAR: u64 = 300;

/// The seat without a conversation: a shell that only stays in its pane.
pub(super) const RAW: &str =
    r#""/bin/sh -c 'printf "> "; stty raw -echo; exec cat -u >/dev/null'""#;

const SHIM: &str = r##"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep);
my ($dir, $real) = ('__DIR__', '__REAL__');
my @args = @ARGV;
if (open(my $file, '<', "$dir/aged")) {
    my $line = <$file> // '';
    close($file);
    if ($line =~ /^(\$\d+) (-?\d+)$/) {
        my ($id, $secs) = ($1, $2);
        my $older = "#{?#{==:#{session_id},$id},#{e|-:#{session_created},$secs},#{session_created}}";
        s/\#\{session_created\}/$older/g for @args;
    }
}
# A tmux that still names the last process of a dead pane, in ae's probe alone.
if (open(my $file, '<', "$dir/dead-pid")) {
    my $pid = <$file> // '';
    close($file);
    if ($args[-1] eq '#{pane_pid} | #{pane_current_command}') {
        $args[-1] = "#{?pane_dead,$pid,#{pane_pid}} | #{?pane_dead,claude,#{pane_current_command}}";
    }
}
# The counter of a turn stands still until ae asks for the watchdog's witness. ae gets
# the witness only when the pane shows another count.
if ($args[-1] eq '@ae_frozen' && -e "$dir/still") {
    my ($verb) = grep { $args[$_] eq 'show-options' } 0 .. $#args;
    my @capture = (@args[0 .. $verb - 1], 'capture-pane', '-p', '-t', $args[-2]);
    my $frame = sub {
        open(my $read, '-|', $real, @capture) or die $!;
        local $/;
        return <$read> // '';
    };
    my $first = $frame->();
    unlink("$dir/still");
    for (1 .. 200) {
        if ($frame->() ne $first) {
            open(my $file, '>', "$dir/moved") or die $!;
            last;
        }
        sleep(0.05);
    }
}
sub held {
    my ($name) = @_;
    my $owner = getppid();
    for (1 .. 1200) {
        last if !-e "$dir/held-$name";
        exit 1 if getppid() != $owner;
        sleep(0.05);
    }
}
if ((grep { $_ eq 'Enter' } @args) && rename("$dir/hold-enter", "$dir/held-enter")) {
    my $code = system {$real} $real, @args;
    held('enter');
    exit($code >> 8);
}
# The pane that ae stops comes back with a program that is no shell.
if ((grep { $_ eq 'respawn-pane' } @args) && unlink("$dir/no-shell")) {
    push(@args, 'exec sleep 600');
}
my $kill = grep { /kill-session/ } @args;
my $make = grep { $_ eq 'new-session' } @args;
my $read = grep { $_ eq 'capture-pane' } @args;
my $probe = grep { /pane_current_command/ } @args;
$probe &&= grep { $_ eq 'display-message' } @args;
for my $point (['kill', $kill], ['new', $make], ['capture', $read], ['probe', $probe]) {
    my ($name, $hit) = @$point;
    next unless $hit;
    if (unlink("$dir/crash-$name")) {
        kill('KILL', getppid());
        exit 1;
    }
    if (-e "$dir/fail-$name") {
        print STDERR "fixture: tmux refuses this command\n";
        exit 1;
    }
    held($name) if rename("$dir/hold-$name", "$dir/held-$name");
}
exec {$real} $real, @args or die $!;
"##;

/// The tool `claude`, run by a copy of perl with that name. It keeps a transcript
/// and a record of its process as Claude does, and logs which conversation each
/// start opened. The file `turn` moves it to another conversation, as a person can,
/// and it draws the file `question` in place of its input box. [`SCREEN`] draws.
const CLAUDE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Cwd qw(getcwd);
use File::Path qw(make_path);
use Time::HiRes qw(sleep time);
my ($root, $home, $cwd) = ('__ROOT__', $ENV{CLAUDE_CONFIG_DIR}, getcwd());
system("stty raw -echo 2>/dev/null");
binmode(STDOUT, ':raw');
$| = 1;
my ($how, $id) = ('none', '-');
for my $i (0 .. $#ARGV - 1) {
    ($how, $id) = ('resume', $ARGV[$i + 1]) if $ARGV[$i] eq '--resume';
    ($how, $id) = ('new', $ARGV[$i + 1]) if $ARGV[$i] eq '--session-id';
}
sub put {
    my ($path, $text) = @_;
    open(my $file, '>', "$path.next") or die $!;
    print $file $text;
    close($file) or die $!;
    rename("$path.next", $path) or die $!;
}
sub transcript {
    my ($of, $from) = @_;
    (my $key = $cwd) =~ s/[^A-Za-z0-9]/-/g;
    my $store = "$home/projects/$key";
    eval { make_path($store); 1 };
    my $fork = $from ? qq|,"forkedFrom":{"sessionId":"$from"}| : '';
    if (open(my $file, '>>', "$store/$of.jsonl")) {
        print $file qq|{"type":"user","sessionId":"$of"$fork}\n|;
        close($file);
    }
}
my ($domain, $born);
if ($^O eq 'linux') {
    open(my $stat, '<', "/proc/$$/stat") or die $!;
    (my $line = <$stat>) =~ s/^.*\) //;
    ($domain, $born) = ('linux::' . readlink("/proc/$$/ns/pid"), (split(/ /, $line))[19]);
} else {
    local ($ENV{TZ}, $ENV{LC_ALL}) = ('UTC0', 'C');
    ($domain, $born) = ('darwin', scalar(`/bin/ps -p $$ -o lstart=`));
    $born =~ s/^\s+|\s+$//g;
}
sub works_in {
    my ($in) = @_;
    make_path("$home/sessions");
    put("$home/sessions/$$.json", qq|{"pid":$$,"procStart":"$born","pidDomain":"$domain","kind":"interactive","cwd":"$cwd","sessionId":"$in"}\n|);
}
transcript($id, '') if $how eq 'new';
works_in($id);
my $border = "\xe2\x94\x80" x 400;
print "\e[?2004h\e[H\e[2J";
if (open(my $question, '<:raw', "$root/question")) {
    local $/;
    (my $frame = <$question>) =~ s/\r?\n/\r\n/g;
    print $frame;
} else {
    print "fake agent transcript\r\n$border\r\n";
    print "\e[1m\xe2\x9d\xaf\e[0m\xc2\xa0\r\n$border\r\n";
    print "  fake-model  ~/x\r\n";
}
put("$root/tool-pid", $$);
open(my $log, '>>', "$root/opened") or die $!;
print $log "$how $id\n";
close($log);
__SCREEN__
my $input = '';
sub slurp {
    open(my $file, '<:raw', $_[0]) or return '';
    local $/;
    return <$file> // '';
}
# Draw the box with all that was typed since the last sent turn. The file `joins`
# holds what a person types right behind a paste.
sub fill {
    $input .= $_[0];
    if ($input =~ /\e\[201~\z/ && -e "$root/joins") {
        $input .= slurp("$root/joins");
        unlink("$root/joins");
    }
    my $draft = $input;
    $draft =~ s/\e\[200~(.*?)\e\[201~/(my $text = $1) =~ tr|\r|\n|; $text/gse;
    return if $draft =~ /\e/;
    $input = '' if $draft =~ /\r\z/;
    $draft =~ s/^.*\r//s;
    $draft =~ s/\n/\r\n  /g;
    $drawn = slurp("$root/question") if $drawn eq '';
    my @rows = split(/\r?\n/, $drawn, -1);
    my ($box) = grep { $rows[$_] =~ /^\xe2\x9d\xaf(?:\xc2\xa0| )*$/ } reverse 0 .. $#rows;
    return if !defined($box);
    $rows[$box] = "\xe2\x9d\xaf\xc2\xa0$draft";
    print "\e[0m\e[H\e[2J" . join("\r\n", @rows);
}
while (1) {
    redraw();
    if (open(my $turn, '<', "$root/turn")) {
        my ($to, $from) = split(/ /, <$turn>);
        close($turn);
        transcript($to, $from eq 'none' ? '' : $from) if $from ne 'unknown';
        works_in($to);
        unlink("$root/turn");
    }
    # Only a test that made this file wants to know what was typed. Then the box
    # shows it, as Claude's does, until a key outside a paste sends it.
    if (-e "$root/typed") {
        vec(my $ready = '', fileno(STDIN), 1) = 1;
        if (select($ready, undef, undef, 0) > 0 && sysread(STDIN, my $bytes, 4096)) {
            open(my $file, '>>:raw', "$root/typed") or die $!;
            print $file $bytes;
            close($file);
            fill($bytes);
        }
    }
    sleep(0.05);
}
"#;

/// What a fake tool does in each round of its loop. It draws the file `screen` once
/// and takes it away. A row with `{T}` counts the seconds of a turn from then on, in
/// one small write, so that no capture ever sees half a frame. The count stands still
/// while the shim's file `still` is there.
const SCREEN: &str = r#"my ($row, $up, $since, $shown, $drawn) = ('', 0, 0, 0, '');
sub redraw {
    if (open(my $file, '<:raw', "$root/screen")) {
        local $/;
        (my $frame = <$file>) =~ s/\r?\n\z//;
        close($file);
        ($row, $up, $since, $shown) = ('', 0, time(), 3);
        my @rows = split(/\r?\n/, $frame, -1);
        $drawn = $frame;
        for my $at (0 .. $#rows) {
            ($row, $up) = ($rows[$at], $#rows - $at) if $rows[$at] =~ /\{T\}/;
        }
        ($frame = join("\r\n", @rows)) =~ s/\{T\}/3/;
        print "\e[0m\e[H\e[2J$frame";
        unlink("$root/screen");
    }
    my $count = 3 + int(time() - $since);
    if ($row ne '' && $count > $shown && !-e "$root/shim/still") {
        (my $text = $row) =~ s/\{T\}/$count/;
        print "\e7\e[${up}A\r$text\e8";
        $shown = $count;
    }
}
"#;

/// The tool `codex`, run by a copy of perl with that name. It has no conversation
/// that ae can read and draws only what [`SCREEN`] draws. Each start first draws the
/// file `startup` when the fixture has one.
const CODEX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep time);
my $root = '__ROOT__';
system("stty raw -echo 2>/dev/null");
binmode(STDOUT, ':raw');
$| = 1;
__SCREEN__
redraw() if link("$root/startup", "$root/screen");
open(my $pid, '>', "$root/tool-pid") or die $!;
print $pid $$;
close($pid);
open(my $log, '>>', "$root/opened") or die $!;
print $log "codex\n";
close($log);
while (1) {
    redraw();
    sleep(0.05);
}
"#;

/// Runs a program as its own child and says when the kernel reports that child
/// stopped by a signal, which only a parent can wait for. It passes on the exit
/// code, and it kills the child when the test itself is gone.
const PARENT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use POSIX qw(:sys_wait_h);
use Time::HiRes qw(sleep);
my ($dir, @argv) = @ARGV;
my $owner = getppid();
my $child = fork();
die $! if !defined $child;
if (!$child) { exec {$argv[0]} @argv or die $!; }
sub tell_test {
    my ($name, $text) = @_;
    open(my $file, '>', "$dir/$name.next") or die $!;
    print $file $text;
    close($file) or die $!;
    rename("$dir/$name.next", "$dir/$name") or die $!;
}
tell_test('late-pid', $child);
while (1) {
    my $seen = waitpid($child, WNOHANG | WUNTRACED);
    if ($seen == $child) {
        # `$?` cannot tell a stop from an exit: a child that ended is reaped now.
        if (kill(0, $child)) { tell_test('late-stopped', $child); }
        else { exit($? & 127 ? 99 : $? >> 8); }
    }
    kill('KILL', $child) if getppid() != $owner;
    sleep(0.02);
}
"#;

/// The fixture's shim directory.
pub(super) fn shim(rig: &Rig) -> PathBuf {
    rig.root.join("shim")
}

pub(super) fn arm(rig: &Rig, point: &str) {
    fs::write(shim(rig).join(point), "").expect("arm the tmux shim");
}

pub(super) fn executable(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("fixture directory");
    fs::write(path, body).expect("fixture program");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable fixture");
    super::warm::script(path);
}

fn command(rig: &Rig, pane: Option<&str>, args: &[&str]) -> Runner {
    let mut cmd = private(ae(), rig, pane);
    cmd.args(args);
    cmd
}

/// `cmd` in the fixture's own state, on its tmux server and behind its shim, as
/// typed in `pane`.
pub(super) fn private(mut cmd: Runner, rig: &Rig, pane: Option<&str>) -> Runner {
    let inherited = cmd
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value)
        .expect("isolated runner PATH")
        .to_owned();
    let path =
        std::env::join_paths(std::iter::once(shim(rig)).chain(std::env::split_paths(&inherited)))
            .expect("fixture PATH");
    cmd.env("PATH", path)
        .env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("TMUX_TMPDIR", &rig.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_SEND_DEFER_SEC", "1")
        .current_dir(&rig.root);
    if let Some(pane) = pane {
        cmd.env("TMUX", format!("{},0,0", rig.socket.display()))
            .env("TMUX_PANE", pane);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub(super) fn said(output: &Output) -> Out {
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

pub(super) fn run(rig: &Rig, pane: Option<&str>, args: &[&str]) -> Out {
    let child = command(rig, pane, args).spawn().expect("private ae");
    said(&child.wait_with_output().expect("private ae output"))
}

/// The words of a peer restart with `tail` behind `--restart`.
fn restart_words<'a>(tail: &[&'a str]) -> Vec<&'a str> {
    [&[ROLE, "--restart"][..], tail].concat()
}

pub(super) fn restart(rig: &Rig, pane: &str, why: &str) -> Out {
    run(rig, Some(pane), &restart_words(&["--reason", why]))
}

/// A running orchestrator on the tool `profile`, beside an ordinary session
/// whose lead pair, worker and spawned seat are all recorded.
pub(super) fn started(rig: Rig, profile: &str) -> Rig {
    let real = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("tmux"))
                .find(|bin| bin.is_file())
        })
        .expect("SETUP: a real tmux on PATH");
    executable(
        &shim(&rig).join("tmux"),
        &SHIM
            .replace("__DIR__", &shim(&rig).display().to_string())
            .replace("__REAL__", &real.display().to_string()),
    );
    executable(&shim(&rig).join("parent"), PARENT);
    // `older` keeps the second in which the tmux server started, so nothing that
    // it must age may be written in that second.
    let server = server_start(&rig);
    wait_for("a second after the server's start", || {
        Timestamp::now().epoch() > server
    });
    let config = format!(
        "[profiles]\nidle = \"/bin/sleep 600\"\nseat = {profile}\n\n\
         [roster]\nlead = idle\norchestrator = seat\n\n\
         [workspace]\nmain = lead\nlayout = vertical\nchat = off\nwatchdog = false\n\
         quota = off\nauto_upgrade = off\n"
    );
    fs::write(rig.root.join("config"), config).expect("fixture profiles");
    let path = rig.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("caller meta");
    fs::write(
        path,
        format!(
            "{meta}context.main=1\ncontext.worker.0=1\n\
             seat.worker.1=builder\nagent_bin.worker.1=codex\nlaunch_id.worker.1=tok-builder\n\
             seat.spawned.0=scout\nagent_bin.spawned.0=codex\nlaunch_id.spawned.0=tok-scout\n"
        ),
    )
    .expect("fixture roster");
    let work = work_dir(&rig);
    fs::create_dir_all(&work).expect("the role's work directory");
    let start = command(&rig, None, &[ROLE, "--no-attach"])
        .current_dir(work)
        .spawn()
        .expect("private ae");
    let out = said(&start.wait_with_output().expect("private ae output"));
    assert_eq!(out.0, Some(0), "SETUP: the role starts: {}", words(&out));
    rig
}

/// An idle orchestrator whose conversation ae knows, so nothing but the reason is
/// needed to restart it.
pub(super) fn plain(tag: &str) -> Rig {
    conversation(tag).0
}

/// A recorded seat of the ordinary session in a pane of its own.
fn seat(rig: &Rig, slot: &str, name: &str) -> String {
    let window = format!("={}:", rig.home);
    let pane = rig
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &window,
            "exec sleep 600",
        ])
        .trim()
        .to_owned();
    for (option, value) in [("@ae_slot", slot), ("@ae_agent", name)] {
        rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
    }
    pane
}

fn colead(rig: &Rig) -> String {
    seat(rig, "worker.0", "colead")
}

/// Where the orchestrator works.
fn work_dir(rig: &Rig) -> PathBuf {
    rig.root.join("work")
}

pub(super) fn role_dir(rig: &Rig) -> PathBuf {
    rig.root.join("sessions").join(ROLE)
}

pub(super) fn row(rig: &Rig, key: &str) -> String {
    let bytes = fs::read(role_dir(rig).join("meta")).expect("role meta");
    let value = ae::meta::first_value(&bytes, key).unwrap_or_default();
    String::from_utf8_lossy(value).into_owned()
}

/// The tmux id of the running orchestrator: a new start has a new one.
pub(super) fn live(rig: &Rig) -> Option<String> {
    rig.tmux(&["list-sessions", "-F", "#{session_name}|#{session_id}"])
        .lines()
        .filter_map(|line| line.split_once('|'))
        .find_map(|(name, id)| (name == ROLE).then(|| id.to_owned()))
}

pub(super) fn role_pane(rig: &Rig) -> String {
    let target = format!("={ROLE}:");
    let read = ["display-message", "-p", "-t", &target, "#{@ae_main_pane}"];
    let pane = rig.tmux(&read).trim().to_owned();
    assert!(pane.starts_with('%'), "SETUP: the role's pane: {pane:?}");
    pane
}

/// The rows of `action`. Each row must be readable, apart from the damaged ones
/// that a test wrote itself.
pub(super) fn rows(rig: &Rig, action: &str) -> Vec<Event> {
    fs::read_to_string(journal(rig))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.starts_with(DAMAGED))
        .map(|line| Event::parse_line(line).expect("a readable journal row"))
        .filter(|event| event.action == action)
        .collect()
}

pub(super) fn journal(rig: &Rig) -> PathBuf {
    role_dir(rig).join("events.jsonl")
}

pub(super) fn summary(event: &Event) -> &str {
    event.summary.as_deref().unwrap_or_default()
}

/// The rows ae itself wrote for the owner's chat: an actor `ae:<…>` is what the
/// bridges mirror from this journal.
fn notices(rig: &Rig) -> Vec<String> {
    rows(rig, "chat")
        .iter()
        .filter(|event| event.actor.starts_with("ae:"))
        .map(|event| summary(event).to_owned())
        .collect()
}

/// What a refusal must leave alone: the running start, and the counts of its
/// starts, of its ordered stops and of the owner's notices.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Facts {
    pub(super) live: Option<String>,
    pub(super) starts: usize,
    pub(super) stops: usize,
    notices: usize,
}

pub(super) fn facts(rig: &Rig) -> Facts {
    Facts {
        live: live(rig),
        starts: rows(rig, "session-start").len(),
        stops: rows(rig, "stop-request").len(),
        notices: notices(rig).len(),
    }
}

pub(super) fn stop_role(rig: &Rig) {
    let out = run(rig, None, &["stop", ROLE]);
    assert_eq!(out.0, Some(0), "SETUP: the role stops: {}", words(&out));
    assert!(live(rig).is_none(), "SETUP: the role is stopped");
}

/// When the private tmux server started. It is young, never ages, and a claim may
/// name it to tell one server from another.
fn server_start(rig: &Rig) -> i64 {
    rig.tmux(&["display-message", "-p", "#{start_time}"])
        .trim()
        .parse()
        .expect("SETUP: the server's start time")
}

/// `text` with each time that the running test wrote moved `secs` back, or ahead
/// for a negative number: an ISO 8601 second, an epoch second or an epoch
/// millisecond. The epoch `server` is not such a time.
fn older(text: &str, secs: i64, server: i64) -> String {
    let now = Timestamp::now().epoch();
    let near = |at: i64| now.abs_diff(at) <= NEAR;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut inside = false;
    while let Some(first) = rest.chars().next() {
        if !inside {
            if let Some(at) = rest.get(..20).and_then(Timestamp::parse)
                && near(at.epoch())
            {
                out.push_str(&Timestamp::from_epoch(at.epoch() - secs).to_string());
                rest = rest.get(20..).unwrap_or_default();
                inside = true;
                continue;
            }
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let (number, tail) = rest.split_at(digits);
            let unit = match digits {
                10 => 1,
                13 => 1000,
                _ => 0,
            };
            if unit > 0
                && !tail.starts_with(char::is_alphanumeric)
                && let Ok(at) = number.parse::<i64>()
                && at != server
                && near(at / unit)
            {
                out.push_str(&(at - secs * unit).to_string());
                rest = tail;
                inside = true;
                continue;
            }
        }
        out.push(first);
        inside = first.is_alphanumeric();
        rest = rest.get(first.len_utf8()..).unwrap_or_default();
    }
    out
}

/// The regular files below `dir` that ae keeps, without the fixture's own ones
/// and without the ordinary session's. A helper is a link to the shared core and
/// is never one of them.
fn files(rig: &Rig, dir: &Path) -> Vec<PathBuf> {
    let fixture = [
        shim(rig),
        rig.root.join("bin"),
        rig.root.join("claude-home"),
        rig.tool.dir.clone(),
    ];
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let Ok(kind) = fs::symlink_metadata(&path) else {
            continue;
        };
        if kind.is_file() {
            found.push(path);
        } else if kind.is_dir() && !fixture.contains(&path) {
            found.extend(files(rig, &path));
        }
    }
    found.sort();
    found
}

fn age_file(path: &Path, secs: i64, server: i64) {
    let kind = fs::metadata(path).expect("a kept file");
    if kind.permissions().readonly() || kind.len() > 1 << 20 {
        return;
    }
    let written = kind.modified().expect("a modification time");
    if let Ok(text) = fs::read_to_string(path) {
        let aged = older(&text, secs, server);
        if aged != text {
            fs::write(path, aged).expect("write the older times");
        }
    }
    let recent = SystemTime::now()
        .duration_since(written)
        .is_ok_and(|age| age.as_secs() <= NEAR);
    let shift = Duration::from_secs(secs.unsigned_abs());
    let time = match (recent, secs < 0) {
        (true, true) => written + shift,
        (true, false) => written - shift,
        (false, _) => written,
    };
    fs::File::options()
        .append(true)
        .open(path)
        .and_then(|file| file.set_modified(time))
        .expect("set the older modification time");
}

/// Everything ae wrote in the last minutes was written `secs` earlier, such as
/// a claim, a journal row or a start time. The tmux session keeps its age.
pub(super) fn age_files(rig: &Rig, secs: i64) {
    let server = server_start(rig);
    for path in files(rig, &rig.root) {
        age_file(&path, secs, server);
    }
}

/// The tmux session of the orchestrator was created `secs` earlier and keeps its
/// id. ae's files keep their times.
fn age_tmux(rig: &Rig, secs: i64) {
    let id = live(rig).expect("SETUP: a running role to age");
    let path = shim(rig).join("aged");
    let before = fs::read_to_string(&path)
        .ok()
        .and_then(|line| {
            let (aged, secs) = line.trim().split_once(' ')?;
            (aged == id).then(|| secs.parse::<i64>().ok())?
        })
        .unwrap_or_default();
    fs::write(path, format!("{id} {}\n", before + secs)).expect("age the tmux session");
}

/// The running orchestrator started `secs` earlier, for tmux and in ae's files.
pub(super) fn age_start(rig: &Rig, secs: i64) {
    age_tmux(rig, secs);
    age_files(rig, secs);
}

/// Whether `text` names the seat `name` of the ordinary session.
fn names(rig: &Rig, text: &str, name: &str) -> bool {
    text.contains(&rig.home) && has_word(text, &[name])
}

fn has_word(text: &str, wanted: &[&str]) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| wanted.contains(&word))
}

/// Whether `line` holds the UTC clock time, `09:00` or `09:00:55`, of a second
/// from `from` to `to`.
fn tells_time(line: &str, from: i64, to: i64) -> bool {
    line.split(|c: char| !c.is_ascii_digit() && c != ':')
        .map(|piece| piece.trim_matches(':'))
        .filter(|clock| matches!(clock.len(), 5 | 8) && clock.find(':') == Some(2))
        .any(|clock| {
            (from..=to).any(|at| {
                let iso = Timestamp::from_epoch(at).to_string();
                iso.get(11..).is_some_and(|time| time.starts_with(clock))
            })
        })
}

/// The durations `line` names, such as `119 s` or `1 min 59 s`: each its
/// seconds and the smallest unit it is written in.
fn durations(line: &str) -> Vec<(i64, i64)> {
    let mut found: Vec<(i64, i64)> = Vec::new();
    let mut number = None;
    let mut joined = false;
    for token in line.split_whitespace() {
        let word = token.trim_matches(|c: char| !c.is_alphanumeric());
        let digits = word.chars().take_while(char::is_ascii_digit).count();
        let (value, unit) = word.split_at(digits);
        let value = value.parse::<i64>().ok().or(number.take());
        if digits > 0 && unit.is_empty() {
            number = value;
            continue;
        }
        let unit = match unit {
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            _ => 0,
        };
        let Some(value) = value.filter(|_| unit > 0) else {
            joined = joined && word == "and";
            continue;
        };
        match found.last_mut() {
            Some(last) if joined && last.1 > unit => {
                *last = (last.0 + value * unit, unit);
            }
            _ => found.push((value * unit, unit)),
        }
        joined = token.ends_with(char::is_alphanumeric);
    }
    found
}

/// Whether `line` names a duration from `low` to `high` seconds, rounded up or
/// down in the unit it is written in.
fn tells_duration(line: &str, low: i64, high: i64) -> bool {
    durations(line)
        .iter()
        .any(|&(secs, unit)| secs > low - unit && secs < high + unit)
}

/// A refusal of the act itself: exit 1, not a usage error, in one line.
fn refused(out: &Out) -> &str {
    assert_eq!(out.0, Some(1), "a refusal: {}", words(out));
    assert_eq!(out.1, "", "a refusal prints no result");
    let lines: Vec<&str> = out
        .2
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 1, "one line: {}", words(out));
    lines[0]
}

fn succeeded(out: &Out) {
    assert_eq!(out.0, Some(0), "the restart is carried out: {}", words(out));
}

/// The loss a restart of a running seat brings, in words the owner can read. A
/// clause that denies the loss is not that.
fn names_lost_work(text: &str) {
    names_lost(text, &["turn", "draft"]);
}

fn names_lost(text: &str, works: &[&str]) {
    let lower = text.to_lowercase();
    for &work in works {
        let clauses: Vec<&str> = lower
            .split(['.', ';', ':', '\u{2014}', '(', ')', '\n'])
            .filter(|clause| has_word(clause, &[work]) && has_word(clause, &["lost"]))
            .collect();
        assert!(!clauses.is_empty(), "the {work} is lost: {text}");
        for clause in clauses {
            assert!(
                !has_word(
                    clause,
                    &[
                        "no", "not", "never", "none", "nothing", "without", "neither", "nor"
                    ]
                ),
                "the loss of the {work} is not denied: {text}"
            );
        }
    }
}

/// The reason of a refusal for the conversation: ae cannot read its store.
fn names_unreadable_store(text: &str) {
    let lower = text.to_lowercase();
    let place = ["store", "transcript"]
        .iter()
        .any(|word| lower.contains(word));
    let failure = [
        "cannot read",
        "cannot be read",
        "could not read",
        "could not be read",
        "not readable",
        "unreadable",
    ]
    .iter()
    .any(|word| lower.contains(word));
    assert!(place && failure, "the store failure is named: {text}");
}

/// The loss of the conversation `id`, and that a new one runs instead.
fn names_lost_conversation(text: &str, id: &str) {
    let lower = text.to_lowercase();
    assert!(
        text.contains(id)
            && (lower.contains("new conversation") || lower.contains("fresh conversation")),
        "the new conversation and the old id {id} are named: {text}"
    );
}

fn restart_by(rig: &Rig, pane: &str, name: &str) {
    age_start(rig, OLD);
    let role = row(rig, "session_id");
    let before = facts(rig);
    let out = restart(rig, pane, WHY);
    succeeded(&out);
    names_lost_work(&words(&out));

    let after = facts(rig);
    assert!(after.live.is_some(), "the orchestrator runs again");
    assert_ne!(after.live, before.live, "it is another start");
    assert_eq!(after.stops, before.stops + 1, "one ordered stop");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(row(rig, "session_id"), role, "the same role session");

    let orders = rows(rig, "orchestrator-restart");
    assert_eq!(orders.len(), 1, "one order row");
    assert!(
        names(rig, summary(&orders[0]), name) && summary(&orders[0]).contains(WHY),
        "the order row holds the caller and the reason: {:?}",
        orders[0]
    );
    let results = rows(rig, "orchestrator-restart-result");
    assert_eq!(results.len(), 1, "one result row");
    let result = summary(&results[0]);
    assert!(
        result.to_lowercase().contains("restarted"),
        "the result row says the result: {result}"
    );
    names_lost_work(result);

    let told = notices(rig);
    assert_eq!(told.len(), 1, "one notice: {told:?}");
    assert!(
        names(rig, &told[0], name) && told[0].contains(WHY),
        "the notice says who and why: {told:?}"
    );
    assert!(
        told[0].to_lowercase().contains("restarted"),
        "the notice says the result: {told:?}"
    );
    names_lost_work(&told[0]);
}

#[test]
fn a_lead_of_another_session_restarts_an_orchestrator_that_declares_work() {
    let rig = plain("peer-main");
    let role = role_pane(&rig);
    let busy = run(
        &rig,
        Some(&role),
        &["@orchestrator", "state", "working", "a turn is running"],
    );
    assert_eq!(busy.0, Some(0), "SETUP: a busy seat: {}", words(&busy));
    restart_by(&rig, &rig.tool.pane, "lead");
}

#[test]
fn a_colead_of_another_session_restarts_the_orchestrator() {
    let rig = plain("peer-second");
    let pane = colead(&rig);
    restart_by(&rig, &pane, "colead");
}

#[test]
fn a_worker_is_refused_with_one_line_that_names_who_can_restart() {
    let rig = plain("peer-worker");
    age_start(&rig, OLD);
    let before = facts(&rig);
    for (slot, name) in [("worker.1", "builder"), ("spawned.0", "scout")] {
        let pane = seat(&rig, slot, name);
        let out = restart(&rig, &pane, WHY);
        let line = refused(&out);
        assert!(
            has_word(line, &["lead"]) && has_word(line, &["colead"]),
            "{slot}: who can do it: {line}"
        );
        assert_eq!(facts(&rig), before, "{slot}: nothing was stopped");
    }
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn the_orchestrator_seat_never_restarts_itself() {
    let rig = plain("peer-self");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let out = restart(&rig, &role_pane(&rig), WHY);
    refused(&out);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn an_empty_or_missing_reason_is_a_usage_error() {
    let rig = plain("peer-usage");
    age_start(&rig, OLD);
    let before = facts(&rig);
    for tail in [
        &[] as &[&str],
        &["--reason"],
        &["--reason", ""],
        &["--reason", "  "],
        &["--new-conversation"],
        &["--reason", "", "--new-conversation"],
        &["--interrupt"],
        &["--reason", "", "--interrupt"],
        &["--interrupt", "--new-conversation"],
    ] {
        let out = run(&rig, Some(&rig.tool.pane), &restart_words(tail));
        assert_eq!(out.0, Some(2), "{tail:?}: {}", words(&out));
        for word in ["--reason", "--interrupt", "--new-conversation"] {
            assert!(out.2.contains(word), "{tail:?}: {word}: {}", words(&out));
        }
        assert_eq!(facts(&rig), before, "{tail:?}: nothing was stopped");
    }
    assert!(rows(&rig, "orchestrator-restart").is_empty(), "no order");
}

#[test]
fn a_stopped_orchestrator_starts_at_once_however_young_its_last_start_is() {
    let rig = plain("peer-stopped");
    let role = row(&rig, "session_id");
    stop_role(&rig);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    let after = facts(&rig);
    assert!(after.live.is_some(), "the orchestrator runs");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(after.stops, before.stops, "there was nothing to stop");
    assert_eq!(after.notices, before.notices + 1, "the owner is told once");
    assert_eq!(row(&rig, "session_id"), role, "the same role session");
}

#[test]
fn a_young_start_is_refused_with_the_time_left_until_three_minutes_are_over() {
    let born = Instant::now();
    let rig = plain("peer-young");
    for left in [120, 60] {
        age_start(&rig, 60);
        let before = facts(&rig);
        let out = restart(&rig, &rig.tool.pane, WHY);
        let line = refused(&out);
        let spent = i64::try_from(born.elapsed().as_secs()).expect("a short test");
        assert!(
            tells_duration(line, left - spent - 1, left),
            "between {} and {left} seconds are left: {line}",
            left - spent - 1
        );
        assert_eq!(facts(&rig), before, "nothing was stopped");
    }
    age_start(&rig, 65);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    assert_eq!(facts(&rig).stops, before.stops + 1);
}

/// The first caller stands inside its stop. The second one learns who ordered
/// the restart and when, without a wait for the first to end.
#[test]
fn a_second_lead_is_told_who_ordered_the_restart_and_when() {
    let rig = plain("peer-second-caller");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let before = facts(&rig);
    arm(&rig, "hold-kill");
    let from = Timestamp::now().epoch();
    let first = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY]),
    )
    .spawn()
    .expect("the first lead");
    let held = shim(&rig).join("held-kill");
    wait_for("the first lead inside its stop", || held.exists());
    let to = Timestamp::now().epoch();

    let out = restart(&rig, &second, OTHER_WHY);
    let line = refused(&out).to_owned();
    assert!(
        held.exists() && live(&rig) == before.live,
        "the first stop is still open: {line}"
    );
    assert!(names(&rig, &line, "lead"), "who ordered it: {line}");
    assert!(
        tells_time(&line, from, to),
        "when it was ordered, {} to {}: {line}",
        Timestamp::from_epoch(from),
        Timestamp::from_epoch(to)
    );

    fs::remove_file(&held).expect("release the first lead");
    succeeded(&said(&first.wait_with_output().expect("the first lead")));
    let after = facts(&rig);
    assert_eq!(after.stops, before.stops + 1, "exactly one stop");
    assert_eq!(after.starts, before.starts + 1, "exactly one start");
    assert_eq!(after.notices, before.notices + 1, "exactly one notice");
}

#[test]
fn two_leads_at_the_same_moment_give_exactly_one_stop() {
    let rig = plain("peer-race");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let before = facts(&rig);
    let tail = restart_words(&["--reason", WHY]);
    let both = [rig.tool.pane.as_str(), second.as_str()]
        .map(|pane| command(&rig, Some(pane), &tail).spawn().expect("a lead"));
    let outs = both.map(|child| said(&child.wait_with_output().expect("a lead ends")));
    let won = outs.iter().filter(|out| out.0 == Some(0)).count();
    assert_eq!(won, 1, "exactly one lead restarts: {outs:?}");
    let after = facts(&rig);
    assert!(after.live.is_some() && after.live != before.live);
    assert_eq!(after.stops, before.stops + 1, "exactly one stop");
    assert_eq!(after.starts, before.starts + 1, "exactly one start");
}

#[test]
fn a_crash_between_stop_and_start_does_not_block_the_next_call() {
    let rig = plain("peer-crash-new");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let role = row(&rig, "session_id");
    arm(&rig, "crash-new");
    let crashed = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(crashed.0, None, "SETUP: killed: {}", words(&crashed));
    assert!(live(&rig).is_none(), "SETUP: stopped and not started");

    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
    assert_eq!(row(&rig, "session_id"), role, "the same role session");
}

/// Caller A claims the running start and ae dies before the stop. Returns the
/// seconds in which A gave its order.
fn unfinished_claim(rig: &Rig, pane: &str, why: &str) -> (i64, i64) {
    let id = live(rig);
    arm(rig, "crash-kill");
    let from = Timestamp::now().epoch();
    let crashed = restart(rig, pane, why);
    let to = Timestamp::now().epoch();
    assert_eq!(crashed.0, None, "SETUP: killed: {}", words(&crashed));
    assert_eq!(live(rig), id, "SETUP: the start survived the crash");
    (from, to)
}

#[test]
fn an_unfinished_claim_blocks_a_running_start_for_three_minutes_only() {
    let rig = plain("peer-crash-kill");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let id = live(&rig);
    let (from, to) = unfinished_claim(&rig, &rig.tool.pane, WHY);
    let before = facts(&rig);
    for age in [0, 120] {
        age_files(&rig, age);
        let out = restart(&rig, &second, OTHER_WHY);
        let line = refused(&out);
        assert!(names(&rig, line, "lead"), "{age} s: who claimed it: {line}");
        assert!(
            tells_time(line, from - age, to - age),
            "{age} s: when it was claimed, {} to {}: {line}",
            Timestamp::from_epoch(from - age),
            Timestamp::from_epoch(to - age)
        );
        assert_eq!(facts(&rig), before, "{age} s: nothing was stopped");
    }
    age_files(&rig, EXPIRED - 120);
    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert_ne!(live(&rig), id, "the expired claim blocks nothing");
}

/// The owner's order is refused before its stop. Its result says nothing about the
/// claim of the lead, which is still fresh.
#[test]
fn the_result_of_another_order_does_not_release_a_fresh_claim() {
    let rig = plain("peer-claim-kept");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let owner = owner_input(&rig, "restart the orchestrator");
    unfinished_claim(&rig, &rig.tool.pane, WHY);
    let before = facts(&rig);

    let home = row(&rig, "config_home.main");
    let cause = spoil(&rig, "home-row");
    let out = run(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--owner-input", &owner]),
    );
    assert!(
        refused(&out).contains(&cause),
        "SETUP: the owner's order is refused: {}",
        words(&out)
    );
    let results = rows(&rig, "orchestrator-restart-result");
    let claim = rows(&rig, "orchestrator-restart").remove(0).reference;
    assert!(
        results.len() == 1 && results[0].reference != claim,
        "SETUP: one result, of the owner's order: {results:?}"
    );
    ae::meta::rewrite(&role_dir(&rig), "config_home.main", Some(&home)).expect("the home again");

    let out = restart(&rig, &second, OTHER_WHY);
    let line = refused(&out);
    assert!(names(&rig, line, "lead"), "the claim still stands: {line}");
    let after = facts(&rig);
    assert_eq!(after.live, before.live, "the running start survives");
    assert_eq!(after.stops, before.stops, "nothing was stopped");
}

/// A new tmux server counts its session ids from the beginning, so an equal id
/// with another creation time is another start.
#[test]
fn a_claim_does_not_block_another_start_with_the_same_tmux_id() {
    let rig = plain("peer-same-id");
    let second = colead(&rig);
    age_start(&rig, OLD);
    unfinished_claim(&rig, &rig.tool.pane, WHY);
    let id = live(&rig);
    age_tmux(&rig, OLD);
    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert_ne!(live(&rig), id, "the claim was for another start");
}

/// Caller A, stopped by a signal behind its claim. However the test ends, A
/// ends too and is reaped.
struct Stalled {
    /// The parent of A, which exits with A's code.
    parent: Option<OwnedChild>,
    pid: String,
}

impl Stalled {
    fn wake(mut self) -> Out {
        assert!(signal("-CONT", &self.pid), "SETUP: wake caller A");
        let parent = self.parent.take().expect("caller A");
        said(&parent.wait_with_output().expect("caller A ends"))
    }
}

impl Drop for Stalled {
    fn drop(&mut self) {
        if let Some(parent) = self.parent.take() {
            // KILL also ends a stopped process, and the parent then reaps it.
            if signal("-KILL", &self.pid) {
                let _ = parent.wait_with_output();
            }
        }
    }
}

pub(super) fn signal(name: &str, pid: &str) -> bool {
    !pid.is_empty()
        && helper_by_name("kill")
            .args([name, pid])
            .status()
            .is_ok_and(|status| status.success())
}

/// Whether the lead has claimed the start, by the evidence that the next caller
/// reads. The rulings do not fix its place, so it is an order row that names the
/// lead or a new file that names the lead's session.
fn claimed(rig: &Rig, before: &[PathBuf]) -> bool {
    let row = rows(rig, "orchestrator-restart")
        .iter()
        .any(|order| names(rig, summary(order), "lead"));
    row || files(rig, &rig.root).iter().any(|path| {
        !before.contains(path)
            && fs::read_to_string(path).is_ok_and(|text| text.contains(&rig.home))
    })
}

/// Hold the lock behind which ae stops and starts the orchestrator.
pub(super) fn hold_lifecycle(rig: &Rig) -> fs::File {
    let lock = fs::File::options()
        .append(true)
        .create(true)
        .open(rig.root.join("sessions/.lifecycle.orchestrator.lock"))
        .expect("the lifecycle lock");
    lock.lock().expect("hold the lifecycle lock");
    lock
}

/// Whether nobody holds one of ae's locks, apart from the lifecycle lock.
fn locks_are_free(rig: &Rig) -> bool {
    files(rig, &rig.root)
        .iter()
        .filter(|path| path.extension().is_some_and(|end| end == "lock"))
        .filter(|path| !path.ends_with(".lifecycle.orchestrator.lock"))
        .all(|path| {
            fs::File::options()
                .append(true)
                .open(path)
                .is_ok_and(|file| file.try_lock().is_ok())
        })
}

/// Caller A holds the claim on an old start and stands before its stop: the
/// test holds the lifecycle lock until A has claimed and the kernel reports it
/// stopped. `second` is then told that the claim is A's, so the claim is proven
/// and not assumed.
fn stalled(rig: &Rig, second: &str) -> Stalled {
    age_start(rig, OLD);
    let before = facts(rig);
    let kept = files(rig, &rig.root);
    let lock = hold_lifecycle(rig);

    let mut parent = private(helper(&shim(rig).join("parent")), rig, Some(&rig.tool.pane));
    parent
        .arg(shim(rig))
        .arg(ae().get_program())
        .args(restart_words(&["--reason", WHY]));
    let mut late = Stalled {
        parent: Some(parent.spawn().expect("caller A")),
        pid: String::new(),
    };
    let told = shim(rig).join("late-pid");
    wait_for("caller A", || told.exists());
    late.pid = fs::read_to_string(told).expect("the pid of caller A");
    wait_for("the claim of caller A", || claimed(rig, &kept));
    let stopped = shim(rig).join("late-stopped");
    wait_for("caller A stopped by the signal and without a lock", || {
        assert!(signal("-STOP", &late.pid), "SETUP: stop caller A");
        wait_for("the stop of caller A", || stopped.exists());
        if locks_are_free(rig) {
            return true;
        }
        // A was inside a write. It goes on to its wait for the lifecycle lock.
        fs::remove_file(&stopped).expect("forget this stop");
        assert!(signal("-CONT", &late.pid), "SETUP: wake caller A");
        false
    });
    drop(lock);

    let out = restart(rig, second, OTHER_WHY);
    assert!(
        names(rig, refused(&out), "lead"),
        "SETUP: the claim is A's: {}",
        words(&out)
    );
    assert_eq!(facts(rig), before, "SETUP: A stopped nothing yet");
    late
}

/// A wakes up, reaches its check under the lifecycle lock, is refused and leaves
/// the running start alone.
fn wakes_up_refused(rig: &Rig, late: Stalled) {
    let before = facts(rig);
    assert!(before.live.is_some(), "SETUP: a running orchestrator");
    let out = late.wake();
    assert_eq!(out.0, Some(1), "A is refused: {}", words(&out));
    assert!(
        !words(&out).contains("another lifecycle operation"),
        "SETUP: A must reach the check under the lock: {}",
        words(&out)
    );
    let after = facts(rig);
    assert_eq!(after.live, before.live, "the running start survives");
    assert_eq!(after.stops, before.stops, "A stopped nothing");
    assert_eq!(after.starts, before.starts, "A started nothing");
}

/// The claim of A expires and B restarts the orchestrator. The start of B is
/// itself older than three minutes when A wakes up, so its age refuses nothing.
#[test]
fn a_late_caller_leaves_the_start_that_replaced_its_own_alone() {
    let rig = plain("peer-late-start");
    let second = colead(&rig);
    let late = stalled(&rig, &second);
    let id = live(&rig);
    age_files(&rig, EXPIRED);
    let out = restart(&rig, &second, OTHER_WHY);
    succeeded(&out);
    assert_ne!(live(&rig), id, "SETUP: B restarted the orchestrator");
    age_start(&rig, OLD);
    wakes_up_refused(&rig, late);
}

/// The claim of A expires, B claims the same start and dies before its stop. The
/// start is the one A claimed and is old: only the claim is no longer A's.
#[test]
fn a_late_caller_that_lost_its_claim_leaves_the_same_start_alone() {
    let rig = plain("peer-late-claim");
    let second = colead(&rig);
    let late = stalled(&rig, &second);
    age_files(&rig, EXPIRED);
    unfinished_claim(&rig, &second, OTHER_WHY);
    wakes_up_refused(&rig, late);
}

/// The claim is still A's and the tmux id is the one A claimed. Only the
/// creation time says that this is another start, and it is an old one.
#[test]
fn a_late_caller_leaves_another_start_with_the_same_tmux_id_alone() {
    let rig = plain("peer-late-id");
    let second = colead(&rig);
    let late = stalled(&rig, &second);
    age_tmux(&rig, OLD);
    wakes_up_refused(&rig, late);
}

/// How many result rows and notices there are.
fn told(rig: &Rig) -> (usize, usize) {
    let results = rows(rig, "orchestrator-restart-result");
    (results.len(), notices(rig).len())
}

/// The caller, one new result row and one new notice since `before` all hear that
/// the restart failed. Returns the three texts.
fn failure_is_told(rig: &Rig, out: &Out, before: (usize, usize)) -> [String; 3] {
    assert_eq!(
        told(rig),
        (before.0 + 1, before.1 + 1),
        "one result row and one notice for this call"
    );
    let results = rows(rig, "orchestrator-restart-result");
    let result = summary(&results[before.0]).to_owned();
    let notice = notices(rig).pop().expect("the notice");
    let texts = [words(out), result, notice];
    for text in &texts {
        assert!(
            text.to_lowercase().contains("fail"),
            "the failure is told: {text}"
        );
    }
    texts
}

/// The three texts of a lead's failed restart of a running orchestrator also name
/// the lost work, and the notice says who and why.
fn loss_is_told(rig: &Rig, texts: &[String; 3]) {
    for text in texts {
        names_lost_work(text);
    }
    let notice = &texts[2];
    assert!(
        names(rig, notice, "lead") && notice.contains(WHY),
        "who and why: {notice}"
    );
}

#[test]
fn a_failed_restart_is_told_once_and_the_next_call_repairs_it() {
    let rig = plain("peer-failed");
    age_start(&rig, OLD);
    let before = told(&rig);
    arm(&rig, "fail-new");
    let out = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(out.0, Some(1), "the start failed: {}", words(&out));
    assert!(live(&rig).is_none(), "SETUP: stopped and not started");
    loss_is_told(&rig, &failure_is_told(&rig, &out, before));

    fs::remove_file(shim(&rig).join("fail-new")).expect("tmux works again");
    let out = restart(&rig, &rig.tool.pane, OTHER_WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
}

/// One restart after each of `ages`, every one allowed, and their notices.
fn restarts(rig: &Rig, ages: &[i64]) -> Vec<String> {
    for &age in ages {
        age_start(rig, age);
        let out = restart(rig, &rig.tool.pane, WHY);
        succeeded(&out);
    }
    let told = notices(rig);
    assert_eq!(told.len(), ages.len(), "one notice for each: {told:?}");
    told
}

/// Whether a notice speaks of the last 60 minutes.
fn counts(text: &str) -> bool {
    let text = text.to_lowercase();
    text.contains("60 min") || text.contains("hour")
}

#[test]
fn a_notice_counts_the_peer_restarts_of_the_last_sixty_minutes_from_the_second_on() {
    let rig = plain("peer-count");
    let told = restarts(&rig, &[OLD, 3700, OLD]);
    assert!(!counts(&told[0]), "the first counts nothing: {}", told[0]);
    assert!(
        !counts(&told[1]),
        "the first was more than 60 minutes ago: {}",
        told[1]
    );
    assert!(
        counts(&told[2]) && has_word(&told[2], &["2", "two"]),
        "two in the last 60 minutes: {}",
        told[2]
    );
}

#[test]
fn a_third_restart_within_the_hour_is_allowed_and_counted() {
    let rig = plain("peer-no-cap");
    let told = restarts(&rig, &[OLD, OLD, OLD]);
    assert!(
        counts(&told[1]) && has_word(&told[1], &["2", "two"]),
        "two in the last 60 minutes: {}",
        told[1]
    );
    assert!(
        counts(&told[2]) && has_word(&told[2], &["3", "three"]),
        "three in the last 60 minutes: {}",
        told[2]
    );
}

/// Only a restart of a running seat by a lead counts. The start of a stopped seat and
/// the owner's restart between two of them do not.
#[test]
fn a_notice_counts_neither_a_start_nor_the_owners_restart() {
    let rig = plain("peer-count-only");
    let owner = owner_input(&rig, "restart the orchestrator");
    restarts(&rig, &[OLD]);

    stop_role(&rig);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    let start = notices(&rig).pop().expect("the notice of the start");
    assert!(!counts(&start), "one restart and one start: {start}");

    let id = live(&rig);
    let tail = restart_words(&["--owner-input", &owner]);
    succeeded(&run(&rig, Some(&rig.tool.pane), &tail));
    assert_ne!(live(&rig), id, "SETUP: the owner restarted a running seat");

    age_start(&rig, OLD);
    succeeded(&restart(&rig, &rig.tool.pane, OTHER_WHY));
    let last = notices(&rig)
        .pop()
        .expect("the notice of the second restart");
    assert!(
        last.contains(OTHER_WHY) && counts(&last) && has_word(&last, &["2", "two"]),
        "two restarts by a lead in the last 60 minutes: {last}"
    );
}

/// The program `claude`: a copy of perl, so that the process has the tool's name.
pub(super) fn install_claude(tool: &Path) {
    fs::copy("/usr/bin/perl", tool).expect("a tool named claude");
    fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).expect("executable fixture");
    super::warm::perl(tool);
}

/// A running orchestrator with a recorded conversation, and that id.
pub(super) fn conversation(tag: &str) -> (Rig, String) {
    conversation_of(tag, "claude")
}

/// The same for the tool `name`, which must name its conversations as Claude does.
pub(super) fn conversation_of(tag: &str, name: &str) -> (Rig, String) {
    conversation_in(tag, name, |command| format!("\"{command}\""))
}

/// The same with the config rows that `profile` makes of the tool's command: the
/// value of the profile `seat`, and further profiles below it.
fn conversation_in(tag: &str, name: &str, profile: impl FnOnce(&str) -> String) -> (Rig, String) {
    let rig = Rig::new(tag);
    let root = rig.root.clone();
    let bin = root.join("bin");
    let (tool, script) = (bin.join(name), bin.join(format!("{name}.pl")));
    executable(
        &script,
        &CLAUDE
            .replace("__SCREEN__", SCREEN)
            .replace("__ROOT__", &root.display().to_string()),
    );
    install_claude(&tool);
    fs::create_dir_all(root.join("claude-home/projects")).expect("a conversation store");
    let profile = profile(&format!(
        "CLAUDE_CONFIG_DIR={} {} {}",
        root.join("claude-home").display(),
        tool.display(),
        script.display()
    ));
    let rig = started(rig, &profile);
    wait_for("the first conversation", || opened(&rig).len() == 1);
    let id = row(&rig, "harness_session.main");
    assert_eq!(
        opened(&rig),
        [format!("new {id}")],
        "SETUP: the recorded conversation is the one that runs"
    );
    (rig, id)
}

/// Which conversation each start of the fake Claude opened, in order.
pub(super) fn opened(rig: &Rig) -> Vec<String> {
    fs::read_to_string(rig.root.join("opened"))
        .unwrap_or_default()
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

fn accept_new_conversation(rig: &Rig) -> Out {
    let tail = restart_words(&["--reason", WHY, "--new-conversation"]);
    run(rig, Some(&rig.tool.pane), &tail)
}

pub(super) fn tool_pid(rig: &Rig) -> String {
    fs::read_to_string(rig.root.join("tool-pid")).expect("the pid of the fake Claude")
}

/// The tool lives in the pane that ae recorded: tmux itself names the program in
/// front there. It is the tool's start number `count`, and its log says how that
/// start opened, which is returned.
pub(super) fn tool_lives(rig: &Rig, count: usize, why: &str) -> String {
    let pane = row(rig, "main_pane");
    let front = "#{session_name}|#{pane_current_command}";
    let read = rig.tmux(&["display-message", "-p", "-t", &pane, front]);
    assert_eq!(
        read.trim(),
        format!("{ROLE}|claude"),
        "{why}: the tool in the recorded pane {pane}"
    );
    wait_for("the log of the tool's start", || opened(rig).len() == count);
    assert!(signal("-0", &tool_pid(rig)), "{why}: that start still runs");
    opened(rig).pop().expect("the last start")
}

/// The live tool goes on in the conversation `id`. It is a copy of `from`, or
/// `from` is `none` for one that began on its own and `unknown` for one without a
/// transcript.
fn goes_on_in(rig: &Rig, id: &str, from: &str) {
    let next = rig.root.join("turn.next");
    fs::write(&next, format!("{id} {from}")).expect("the other conversation");
    fs::rename(&next, rig.root.join("turn")).expect("tell the tool");
    let record = rig
        .root
        .join(format!("claude-home/sessions/{}.json", tool_pid(rig)));
    wait_for("the tool in the other conversation", || {
        !rig.root.join("turn").exists()
            && fs::read_to_string(&record).is_ok_and(|text| text.contains(id))
    });
}

/// ae cannot read whether the store holds the conversation: its directory is a
/// link to itself, which no permission of the test's user can read around.
pub(super) fn break_store(rig: &Rig) {
    let projects = rig.root.join("claude-home/projects");
    fs::rename(&projects, rig.root.join("claude-home/away")).expect("move the store");
    std::os::unix::fs::symlink("projects", &projects).expect("an unreadable store");
}

/// The result row and the owner's notice both name the lost conversation.
fn lost_conversation_is_told(rig: &Rig, old: &str) {
    wait_for("the second conversation", || opened(rig).len() == 2);
    let last = opened(rig).pop().expect("the second start");
    assert!(
        last.starts_with("new ") && !last.contains(old),
        "SETUP: a new conversation runs: {last}"
    );
    let results = rows(rig, "orchestrator-restart-result");
    names_lost_conversation(summary(results.last().expect("a result row")), old);
    let told = notices(rig);
    assert_eq!(told.len(), 1, "one notice: {told:?}");
    names_lost_conversation(&told[0], old);
}

#[test]
fn a_restart_resumes_the_recorded_conversation() {
    let (rig, id) = conversation("peer-conv-same");
    age_start(&rig, OLD);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    wait_for("the resumed conversation", || opened(&rig).len() == 2);
    assert_eq!(opened(&rig)[1], format!("resume {id}"));
    assert_eq!(row(&rig, "harness_session.main"), id);
    let choice = recorded(&rig).expect("the recorded start");
    assert!(
        choice.start == ae::conversation::Start::Resumed && choice.id == id,
        "SETUP: a proven resume: {choice:?}"
    );
    let [result, notice] = last_told(&rig);
    for text in [words(&out), result, notice] {
        assert!(!doubts(&text), "a proven resume carries no doubt: {text}");
    }
}

/// Another seat records the conversation of the running orchestrator. A restart
/// would lose it, so ae refuses and names the holder, and goes on only for a caller
/// who accepts the new conversation.
#[test]
fn a_restart_does_not_silently_lose_a_conversation_that_another_seat_records() {
    let (rig, id) = conversation("peer-conv-held");
    age_start(&rig, OLD);
    let holder = rig.root.join("sessions/peer");
    fs::create_dir_all(&holder).expect("another session");
    fs::write(
        holder.join("meta"),
        format!(
            "session=peer\nsession_id=99999999-9999-4999-8999-999999999999\nmode=local\nschema=2\nseat.main=holder\nagent_bin.main=claude\n\
             harness_session.main={id}\n"
        ),
    )
    .expect("the holder");

    let out = restart(&rig, &rig.tool.pane, WHY);
    let line = refused(&out);
    for piece in [id.as_str(), "peer/holder", "--new-conversation"] {
        assert!(line.contains(piece), "{piece:?} in {line}");
    }
    assert_eq!(opened(&rig).len(), 1, "nothing was stopped or started");
    assert_eq!(row(&rig, "harness_session.main"), id);

    succeeded(&accept_new_conversation(&rig));
    lost_conversation_is_told(&rig, &id);
    assert_ne!(row(&rig, "harness_session.main"), id);
}

/// Whether ae says that it cannot confirm something.
fn doubts(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "cannot confirm",
        "could not confirm",
        "cannot prove",
        "could not prove",
        "cannot verify",
        "could not verify",
        "not confirmed",
        "not proven",
        "unconfirmed",
        "unproven",
    ]
    .iter()
    .any(|word| text.contains(word))
}

/// The caller, the result row and the owner all hear that ae cannot confirm that the
/// conversation `id` goes on.
fn doubt_is_told(rig: &Rig, out: &Out, id: &str) {
    let [result, notice] = last_told(rig);
    for text in [words(out), result, notice] {
        assert!(
            text.split('.')
                .any(|part| part.contains(id) && doubts(part)),
            "the doubt about {id}: {text}"
        );
    }
}

/// The choice that ae recorded for the newest start of the tool.
fn recorded(rig: &Rig) -> Option<ae::conversation::Record> {
    let text = fs::read_to_string(journal(rig)).unwrap_or_default();
    text.lines()
        .rev()
        .find_map(|line| ae::conversation::decode(&Event::parse_line(line).ok()?)?.ok())
}

/// ae cannot look into the store of Grok, so it hands Grok the recorded id and cannot
/// know what came of it.
#[test]
fn a_resume_that_ae_cannot_prove_is_told_with_its_doubt() {
    let rig = Rig::new("peer-conv-unproven");
    let root = rig.root.clone();
    let (tool, script) = (root.join("bin/grok"), root.join("bin/grok.pl"));
    executable(
        &script,
        &CODEX
            .replace("__SCREEN__", SCREEN)
            .replace("__ROOT__", &root.display().to_string()),
    );
    install_claude(&tool);
    let rig = started(rig, &format!("\"{} {}\"", tool.display(), script.display()));
    wait_for("the first start", || opened(&rig).len() == 1);
    let id = row(&rig, "harness_session.main");
    assert_eq!(id.len(), 36, "SETUP: a recorded conversation: {id:?}");

    age_start(&rig, OLD);
    let out = accept_new_conversation(&rig);
    succeeded(&out);
    let choice = recorded(&rig).expect("the recorded start");
    assert!(
        choice.start == ae::conversation::Start::Unproven && choice.id == id,
        "SETUP: a resume without a proof: {choice:?}"
    );
    doubt_is_told(&rig, &out, &id);
}

/// The record names another conversation when the new pane at last runs the tool, and
/// ae resumes that one.
#[test]
fn a_resume_of_another_conversation_is_told_with_its_doubt() {
    let (rig, id) = conversation("peer-conv-moved");
    age_start(&rig, OLD);
    let slow = slow_shell(&rig);
    arm(&rig, "hold-enter");
    let child = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY]),
    )
    .spawn()
    .expect("the restart");
    let held = shim(&rig).join("held-enter");
    wait_for("the line of the new pane", || held.exists());
    let kept = files(&rig, &rig.root.join("claude-home/projects"))
        .into_iter()
        .find(|path| path.ends_with(format!("{id}.jsonl")))
        .expect("SETUP: the transcript");
    fs::copy(&kept, kept.with_file_name(format!("{ELSEWHERE}.jsonl"))).expect("another one");
    forget_conversation(&rig, Some(ELSEWHERE));
    fs::remove_file(&slow).expect("release the shell");
    wait_for("the second start", || opened(&rig).len() == 2);
    fs::remove_file(&held).expect("release the caller");

    let out = said(&child.wait_with_output().expect("the restart ends"));
    succeeded(&out);
    assert_eq!(
        opened(&rig)[1],
        format!("resume {ELSEWHERE}"),
        "SETUP: the other conversation runs"
    );
    doubt_is_told(&rig, &out, &id);
}

#[test]
fn a_running_turn_survives_when_its_conversation_cannot_be_proven() {
    let (rig, id) = conversation("peer-conv-kept");
    age_start(&rig, OLD);
    break_store(&rig);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(out.0, Some(1), "refused: {}", words(&out));
    assert!(
        out.2.contains("--new-conversation") && out.2.contains("conversation"),
        "the reason and the way on: {}",
        words(&out)
    );
    names_unreadable_store(&out.2);
    assert_eq!(facts(&rig), before, "the live turn was not stopped");
    assert_eq!(opened(&rig), [format!("new {id}")], "no other start");
    assert_eq!(row(&rig, "harness_session.main"), id);
}

/// The refusal before it must not block the call that accepts the loss.
#[test]
fn a_lead_accepts_a_new_conversation_and_the_loss_is_named() {
    let (rig, id) = conversation("peer-conv-new");
    age_start(&rig, OLD);
    break_store(&rig);
    let first = restart(&rig, &rig.tool.pane, WHY);
    assert_eq!(first.0, Some(1), "refused: {}", words(&first));
    let before = live(&rig);
    succeeded(&accept_new_conversation(&rig));
    assert_ne!(live(&rig), before, "the orchestrator restarted");
    lost_conversation_is_told(&rig, &id);
}

#[test]
fn a_stopped_orchestrator_starts_without_its_conversation_and_names_the_loss() {
    let (rig, id) = conversation("peer-conv-stopped");
    stop_role(&rig);
    break_store(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    succeeded(&out);
    assert!(live(&rig).is_some(), "the orchestrator runs");
    lost_conversation_is_told(&rig, &id);
}

/// The strict line lets a start resume exactly its conversation or do nothing. A
/// lead who accepts the loss must not end up with an empty pane.
#[test]
fn an_accepted_loss_leaves_a_running_tool_despite_a_strict_resume_line() {
    let (rig, _) = conversation("peer-strict");
    break_store(&rig);
    for running in [true, false] {
        if running {
            age_start(&rig, OLD);
        } else {
            stop_role(&rig);
        }
        let id = row(&rig, "harness_session.main");
        fs::write(
            ae::run::must_resume_marker(&role_dir(&rig), "main"),
            format!("{id} {}\n", row(&rig, "launch_id.main")),
        )
        .expect("the strict resume line");
        let count = opened(&rig).len() + 1;
        succeeded(&accept_new_conversation(&rig));
        let last = tool_lives(&rig, count, &format!("running {running}"));
        assert!(
            last.starts_with("new ") && !last.contains(&id),
            "running {running}: a new conversation: {last}"
        );
    }
}

/// The tool's file is there and its interpreter is not, so a session stands and its
/// pane never runs the tool.
fn break_tool(rig: &Rig) {
    let tool = rig.root.join("bin/claude");
    fs::remove_file(&tool).expect("remove the tool");
    fs::write(&tool, "#!/nonexistent/interpreter\n").expect("a tool that cannot run");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("executable fixture");
}

fn mend_tool(rig: &Rig) {
    let tool = rig.root.join("bin/claude");
    fs::remove_file(&tool).expect("remove the broken tool");
    install_claude(&tool);
}

/// A restart with the broken tool ends in a bounded time and is no success: the
/// caller hears that the session stands without its tool, and the next call.
/// Returns the texts of the failure.
fn brings_no_tool(rig: &Rig, tail: &[&str]) -> [String; 3] {
    let before = (opened(rig).len(), told(rig));
    let child = command(rig, Some(&rig.tool.pane), &restart_words(tail))
        .spawn()
        .expect("private ae");
    ends_without_a_tool(rig, child, before)
}

/// The same for the caller `child`, with the counts of tool starts and of told results
/// from before its call.
fn ends_without_a_tool(
    rig: &Rig,
    mut child: OwnedChild,
    (count, before): (usize, (usize, usize)),
) -> [String; 3] {
    let until = Instant::now() + Duration::from_mins(1);
    while matches!(child.try_wait(), Ok(None)) {
        assert!(Instant::now() < until, "the wait for the tool is bounded");
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = said(&child.wait_with_output().expect("private ae output"));
    assert_eq!(out.0, Some(1), "no tool runs: {}", words(&out));
    assert!(
        live(rig).is_some() && opened(rig).len() == count,
        "SETUP: a session stands without its tool"
    );
    let texts = failure_is_told(rig, &out, before);
    let text = &texts[0];
    assert!(
        text.contains("the session stands without a running tool") && !text.contains("is stopped"),
        "the session stands: {text}"
    );
    assert!(
        text.contains("ae orchestrator --restart"),
        "the next call is named: {text}"
    );
    texts
}

/// A start without a tool protects nothing: another lead's call right behind it
/// brings the tool up.
#[test]
fn a_start_without_a_running_tool_is_a_failure_that_the_next_call_repairs() {
    let (rig, _) = conversation("peer-no-tool");
    let second = colead(&rig);
    for running in [true, false] {
        if running {
            age_start(&rig, OLD);
        } else {
            stop_role(&rig);
        }
        let (before, count) = (live(&rig), opened(&rig).len());
        break_tool(&rig);
        let texts = brings_no_tool(&rig, &["--reason", WHY]);
        assert_ne!(live(&rig), before, "SETUP: running {running}: a new start");
        if running {
            loss_is_told(&rig, &texts);
        }
        mend_tool(&rig);
        succeeded(&restart(&rig, &second, OTHER_WHY));
        tool_lives(&rig, count + 1, &format!("running {running}"));
    }
}

/// What the process is that ae recorded as the new start. These tests read the process
/// table, so they are a module of their own, which the Mac subset names.
mod start_state {
    use super::{
        OLD, Rig, WHY, age_start, arm, command, ends_without_a_tool, executable, fs,
        helper_by_name, loss_is_told, opened, plain, recorded, restart_words, row, shim, signal,
        told, tool_pid, wait_for,
    };

    /// The shell of a pane that starts each line as its own child and never waits for it,
    /// so a child that ends stays a zombie.
    const CARELESS: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
while (my $line = <STDIN>) {
    my $child = fork();
    die $! if !defined $child;
    if (!$child) { exec('/bin/sh', '-c', "exec $line") or die $!; }
}
"#;

    /// A tool that lives on without its pane.
    const HARDY: &str = r#"use strict;
use warnings;
my $root = '__ROOT__';
$SIG{HUP} = 'IGNORE';
open(my $up, '>', "$root/hardy") or die $!;
close($up);
sleep(1) while -d "$root/bin";
"#;

    /// The parent, the state and the program of the process `pid`.
    fn process(pid: &str) -> Option<(String, String, String)> {
        let read = helper_by_name("ps")
            .args(["-o", "ppid=,stat=,comm=", "-p", pid])
            .output()
            .expect("SETUP: the process table");
        let text = String::from_utf8_lossy(&read.stdout).into_owned();
        let mut fields = text.split_whitespace();
        let (parent, state) = (fields.next()?, fields.next()?);
        let program = fields.next()?.rsplit('/').next()?;
        Some((parent.to_owned(), state.to_owned(), program.to_owned()))
    }

    /// Whether `pid` is the first process of the orchestrator's main pane or below it.
    fn in_main_pane(rig: &Rig, pid: &str) -> bool {
        let pane = row(rig, "main_pane");
        let read = rig.tmux(&["display-message", "-p", "-t", &pane, "#{pane_pid}"]);
        let mut at = pid.to_owned();
        for _ in 0..20 {
            if at == read.trim() {
                return true;
            }
            let Some((parent, ..)) = process(&at) else {
                return false;
            };
            at = parent;
        }
        false
    }

    /// A process that ends with the test, however the test ends.
    struct Ended(String);

    impl Drop for Ended {
        fn drop(&mut self) {
            signal("-KILL", &self.0);
        }
    }

    /// The process that ae recorded as the new start is `what`, which `holds` proves, and
    /// so the restart is no success. The caller stands behind the key that starts the line
    /// of the new pane until `then` is done and `holds` is true, so ae never sees the
    /// process before.
    fn start_is_no_success(
        rig: &Rig,
        what: &str,
        then: impl FnOnce(),
        holds: impl Fn(&str) -> bool,
    ) {
        let (before, old) = ((opened(rig).len(), told(rig)), tool_pid(rig));
        arm(rig, "hold-enter");
        let child = command(
            rig,
            Some(&rig.tool.pane),
            &restart_words(&["--reason", WHY]),
        )
        .spawn()
        .expect("the restart");
        let held = shim(rig).join("held-enter");
        wait_for("the line of the new pane", || held.exists());
        let newest = || {
            let key = recorded(rig)?.start_key;
            key.rsplit(':').next().map(ToOwned::to_owned)
        };
        wait_for("the record of the new start", || {
            newest().is_some_and(|pid| pid != old)
        });
        let start = Ended(newest().expect("the recorded process"));
        then();
        wait_for(what, || holds(&start.0));
        fs::remove_file(&held).expect("release the caller");
        loss_is_told(rig, &ends_without_a_tool(rig, child, before));
        assert!(holds(&start.0), "SETUP: until the end: {what}");
    }

    /// ae records the start, asks the tool for its version and only then becomes the tool.
    /// The question stops ae there.
    #[test]
    fn a_start_that_is_still_ae_itself_is_no_success() {
        let rig = plain("peer-still-ae");
        age_start(&rig, OLD);
        let config = rig.root.join("config");
        let text = fs::read_to_string(&config).expect("the fixture's config");
        fs::write(&config, format!("{text}version_probe = on\n")).expect("ask for the version");
        // The first pane of a session starts before ae sets the session's environment.
        for (key, path) in [("AE_HOME", &rig.root), ("CONFIG_FILE", &config)] {
            rig.tmux(&["set-environment", "-g", key, &path.display().to_string()]);
        }
        let tool = rig.root.join("bin/claude");
        fs::remove_file(&tool).expect("remove the tool");
        executable(&tool, "#!/bin/sh\nkill -STOP \"$PPID\"\n");
        start_is_no_success(
            &rig,
            "ae itself in the main pane",
            || (),
            |pid| {
                process(pid).is_some_and(|(_, state, name)| state.starts_with('T') && name == "ae")
                    && in_main_pane(&rig, pid)
            },
        );
    }

    #[test]
    fn a_start_that_is_a_zombie_is_no_success() {
        let rig = plain("peer-zombie");
        age_start(&rig, OLD);
        let shell = shim(&rig).join("careless");
        executable(&shell, CARELESS);
        let run_shell = format!("exec '{}'", shell.display());
        rig.tmux(&["set-option", "-g", "default-command", &run_shell]);
        fs::write(rig.root.join("bin/claude.pl"), "exit 0;\n").expect("a tool that ends at once");
        start_is_no_success(
            &rig,
            "a zombie below the main pane",
            || (),
            |pid| {
                process(pid).is_some_and(|(_, state, _)| state.starts_with('Z'))
                    && in_main_pane(&rig, pid)
            },
        );
    }

    /// The tool runs, but the main pane has another first process, as after a respawn.
    #[test]
    fn a_start_that_runs_outside_the_main_pane_is_no_success() {
        let rig = plain("peer-outside");
        age_start(&rig, OLD);
        let root = rig.root.display().to_string();
        fs::write(
            rig.root.join("bin/claude.pl"),
            HARDY.replace("__ROOT__", &root),
        )
        .expect("a tool that outlives its pane");
        start_is_no_success(
            &rig,
            "a running tool outside the main pane",
            || {
                wait_for("the new tool", || rig.root.join("hardy").exists());
                let pane = row(&rig, "main_pane");
                rig.tmux(&["respawn-pane", "-k", "-t", &pane, "exec sleep 600"]);
            },
            |pid| {
                process(pid)
                    .is_some_and(|(_, state, name)| !state.starts_with('Z') && name == "claude")
                    && !in_main_pane(&rig, pid)
            },
        );
    }
}

/// The shell of each new pane waits while the returned file is there.
fn slow_shell(rig: &Rig) -> PathBuf {
    let (slow, shell) = (rig.root.join("slow"), shim(rig).join("shell"));
    executable(
        &shell,
        &format!(
            "#!/bin/sh\nwhile [ -e '{}' ]; do sleep 0.05; done\nexec /bin/sh\n",
            slow.display()
        ),
    );
    let run_shell = format!("exec '{}'", shell.display());
    rig.tmux(&["set-option", "-g", "default-command", &run_shell]);
    fs::write(&slow, "").expect("hold the shell of the next pane");
    slow
}

/// On a loaded host the shell of the new pane is slow. It runs the start only when
/// the first call has already reported that no tool runs. From then on the tool is
/// there, and its start is protected like every other.
#[test]
fn a_tool_that_came_up_after_the_failure_was_told_is_not_stopped_again() {
    let (rig, _) = conversation("peer-late-tool");
    let second = colead(&rig);
    age_start(&rig, OLD);
    let slow = slow_shell(&rig);
    let born = Instant::now();
    brings_no_tool(&rig, &["--reason", WHY]);

    fs::remove_file(&slow).expect("release the shell");
    wait_for("the late tool", || opened(&rig).len() == 2);
    tool_lives(&rig, 2, "SETUP: the late tool");
    let (before, pid) = (facts(&rig), tool_pid(&rig));
    let out = restart(&rig, &second, OTHER_WHY);
    let line = refused(&out);
    let spent = i64::try_from(born.elapsed().as_secs()).expect("a short test");
    assert!(
        tells_duration(line, 180 - spent - 1, 180),
        "between {} and 180 seconds are left: {line}",
        180 - spent - 1
    );
    assert_eq!(facts(&rig), before, "nothing was stopped");
    tool_lives(&rig, 2, "the late tool");
    assert_eq!(tool_pid(&rig), pid, "the same tool");
}

#[test]
fn the_owners_restart_without_a_running_tool_is_a_failure_too() {
    let (rig, _) = conversation("peer-owner-no-tool");
    let id = owner_input(&rig, "restart the orchestrator");
    break_tool(&rig);
    brings_no_tool(&rig, &["--owner-input", &id]);
    mend_tool(&rig);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 2, "the lead's call behind it");
}

#[test]
fn a_tool_that_stands_at_a_question_of_its_vendor_counts_as_started() {
    let (rig, _) = conversation("peer-question");
    age_start(&rig, OLD);
    fs::write(rig.root.join("question"), QUESTION).expect("the vendor's question");
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 2, "at the question");
    let screen = rig.tmux(&["capture-pane", "-p", "-t", &row(&rig, "main_pane")]);
    assert!(
        screen.contains("This session belongs to another account"),
        "SETUP: the question is still drawn: {screen}"
    );
}

/// Make the start impossible for `cause`, whatever conversation it opens. Returns
/// the words by which a refusal names that cause.
fn spoil(rig: &Rig, cause: &str) -> String {
    let set = |key: &str, value: &str| {
        ae::meta::rewrite(&role_dir(rig), key, Some(value)).expect("the role's record");
    };
    match cause {
        "work-dir" => {
            let dir = row(rig, "work_dir");
            assert!(dir.ends_with("/work"), "SETUP: the role's directory: {dir}");
            fs::rename(work_dir(rig), rig.root.join("moved")).expect("move the directory away");
            dir
        }
        // The conversation lives in a default home that now leads elsewhere.
        "home" => {
            let kept = row(rig, "config_home.main");
            set("config_home.main", &format!("implicit:{kept}"));
            set("config_home_base.main", &rig.root.display().to_string());
            kept
        }
        "home-row" => {
            set("config_home.main", "no absolute path");
            "config_home".to_owned()
        }
        "strict-record" => {
            let record = ae::run::must_resume_marker(&role_dir(rig), "main");
            fs::create_dir(record).expect("a record that cannot be read");
            "must_resume.main".to_owned()
        }
        _ => unreachable!("no such cause: {cause}"),
    }
}

#[test]
fn a_start_that_must_fail_is_refused_before_the_stop_with_and_without_the_flag() {
    for cause in ["work-dir", "home", "home-row", "strict-record"] {
        let (rig, _) = conversation(&format!("peer-{cause}"));
        age_start(&rig, OLD);
        let named = spoil(&rig, cause);
        let before = facts(&rig);
        let calls: [(bool, &[&str]); 4] = [
            (false, &["--reason", WHY]),
            (false, &["--reason", WHY, "--new-conversation"]),
            (true, &["--reason", WHY]),
            (true, &["--reason", WHY, "--interrupt"]),
        ];
        for (turn, tail) in calls {
            if turn {
                shows_turn(&rig);
            }
            let out = run(&rig, Some(&rig.tool.pane), &restart_words(tail));
            let text = words(&out);
            assert_eq!(out.0, Some(1), "{cause} {tail:?}: refused: {text}");
            assert!(text.contains(&named), "{cause} {tail:?}: why: {text}");
            assert!(
                !text.contains("--new-conversation") && !text.contains("--interrupt"),
                "{cause} {tail:?}: a flag that does not help is not advised: {text}"
            );
            assert_eq!(facts(&rig), before, "{cause} {tail:?}: nothing was stopped");
        }
        tool_lives(&rig, 1, cause);
    }
}

/// The last result row and the last notice name the conversation that was live.
fn live_conversation_is_told(rig: &Rig) {
    let results = rows(rig, "orchestrator-restart-result");
    let result = summary(results.last().expect("a result row"));
    let told = notices(rig);
    let notice = told.last().expect("the notice");
    for text in [result, notice] {
        assert!(text.contains(ELSEWHERE), "the live conversation: {text}");
    }
}

#[test]
fn a_tool_in_another_conversation_is_stopped_only_when_a_lead_accepts_it() {
    let (rig, id) = conversation("peer-conv-other");
    age_start(&rig, OLD);
    let before = facts(&rig);
    for from in ["unknown", "none"] {
        goes_on_in(&rig, ELSEWHERE, from);
        let out = restart(&rig, &rig.tool.pane, WHY);
        assert_eq!(out.0, Some(1), "{from}: refused: {}", words(&out));
        assert!(
            out.2.contains(&id) && out.2.contains(ELSEWHERE),
            "{from}: both conversations: {}",
            words(&out)
        );
        assert_eq!(facts(&rig), before, "{from}: nothing was stopped");
    }
    succeeded(&accept_new_conversation(&rig));
    assert_ne!(live(&rig), before.live, "the orchestrator restarted");
    tool_lives(&rig, 2, "the accepted restart");
    live_conversation_is_told(&rig);
}

/// Claude can go on in a copy of its conversation. ae records that copy itself on
/// the way to the stop, which is no reason to refuse.
#[test]
fn a_copy_that_ae_records_on_the_way_is_resumed_by_the_one_restart() {
    let (rig, id) = conversation("peer-conv-copy");
    age_start(&rig, OLD);
    goes_on_in(&rig, ELSEWHERE, &id);
    let before = facts(&rig);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    let last = tool_lives(&rig, 2, "the copy");
    assert_eq!(last, format!("resume {ELSEWHERE}"));
    assert_eq!(row(&rig, "harness_session.main"), ELSEWHERE);
    let after = facts(&rig);
    assert_eq!(after.stops, before.stops + 1, "one stop");
    assert_eq!(after.starts, before.starts + 1, "one start");
}

/// What the pane of the orchestrator shows, read as ae reads it.
pub(super) fn screen(rig: &Rig) -> String {
    let pane = row(rig, "main_pane");
    rig.tmux(&[
        "capture-pane",
        "-p",
        "-J",
        "-S",
        "-40",
        "-E",
        "-",
        "-t",
        &pane,
    ])
}

/// The running tool draws `frame`, whose last rows hold `end`.
pub(super) fn shows(rig: &Rig, frame: &str, end: &str) {
    let (next, file) = (rig.root.join("screen.next"), rig.root.join("screen"));
    fs::write(&next, frame).expect("the next screen");
    fs::rename(&next, &file).expect("tell the tool");
    wait_for("the drawn screen", || {
        !file.exists() && screen(rig).contains(end)
    });
}

/// `frame` with the time of its turn, `(<time>`, counted by the tool.
fn turning(frame: &str, time: &str) -> String {
    assert_eq!(frame.matches(time).count(), 1, "SETUP: one time: {frame}");
    frame.replace(time, "({T}s")
}

fn shows_turn(rig: &Rig) {
    shows(rig, &turning(TURN, "(1s"), TURN_ROW);
    let drawn = screen(rig);
    assert_eq!(
        ae::harness_state::classify(&drawn, ae::tool::ToolKind::Claude),
        ae::harness_state::HarnessState::Busy,
        "SETUP: a running turn: {drawn}"
    );
}

/// The words of the one whole command that a refusal hands the lead. It stands
/// between backquotes or ends the refusal. A shell reads it, as it does when the lead
/// repeats it.
fn to_repeat(line: &str) -> Vec<String> {
    const COMMAND: &str = "ae orchestrator --restart ";
    assert_eq!(line.matches(COMMAND).count(), 1, "one command: {line}");
    let (before, tail) = line.split_once(COMMAND).expect("the command");
    let tail = if before.ends_with('`') {
        &tail[..tail.rfind('`').expect("the closing backquote")]
    } else {
        let tail = tail.trim_end();
        let tail = tail.strip_suffix("Nothing was changed.").unwrap_or(tail);
        tail.trim_end_matches(['.', ' '])
    };
    let read = helper(Path::new("/bin/sh"))
        .args(["-c", &format!("printf '%s\\n' {tail}")])
        .output()
        .expect("the shell reads the command");
    assert!(read.status.success(), "a shell reads it: {line}");
    let words = String::from_utf8(read.stdout).expect("plain words");
    [ROLE, "--restart"]
        .into_iter()
        .chain(words.lines())
        .map(ToOwned::to_owned)
        .collect()
}

/// A refusal that names exactly the `flags` this restart needs, in the one command
/// that carries the reason `why` on, in any order. Returns that command.
fn asks_for(out: &Out, why: &str, flags: &[&str]) -> Vec<String> {
    let line = refused(out);
    let command = to_repeat(line);
    let mut named: Vec<&str> = command[2..].iter().map(String::as_str).collect();
    let at = named
        .iter()
        .position(|word| *word == "--reason")
        .unwrap_or_else(|| panic!("the reason is repeated: {line}"));
    let reason: Vec<&str> = named.drain(at..named.len().min(at + 2)).collect();
    assert_eq!(reason, ["--reason", why], "the same order: {line}");
    named.sort_unstable();
    assert_eq!(named, flags, "the flags of this restart: {line}");
    command
}

fn repeat(rig: &Rig, pane: &str, command: &[String]) -> Out {
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    run(rig, Some(pane), &command)
}

/// The last result row and the last notice of the orchestrator's restarts.
fn last_told(rig: &Rig) -> [String; 2] {
    let results = rows(rig, "orchestrator-restart-result");
    [
        summary(results.last().expect("a result row")).to_owned(),
        notices(rig).pop().expect("a notice"),
    ]
}

/// A reason that a shell reads as something else unless it is quoted.
const HARD_WHY: &str = "it doesn't answer; \"$HOME\" is full";

/// The refusal costs nothing: the same tool goes on, the owner hears nothing, and
/// the other lead can repeat the printed command at once.
#[test]
fn a_running_turn_is_stopped_only_when_a_lead_accepts_its_loss() {
    let (rig, id) = conversation("peer-turn");
    let second = colead(&rig);
    age_start(&rig, OLD);
    shows_turn(&rig);
    let (before, pid) = (facts(&rig), tool_pid(&rig));
    let accepted = run(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY, "--new-conversation"]),
    );
    assert!(
        refused(&accepted).contains("--interrupt"),
        "a new conversation accepts no lost turn: {}",
        words(&accepted)
    );
    let out = restart(&rig, &rig.tool.pane, HARD_WHY);
    let command = asks_for(&out, HARD_WHY, &["--interrupt"]);
    assert!(has_word(&out.2, &["turn"]), "what runs: {}", out.2);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    tool_lives(&rig, 1, "the refused restart");
    assert_eq!(tool_pid(&rig), pid, "the same tool");

    let out = repeat(&rig, &second, &command);
    succeeded(&out);
    assert_eq!(facts(&rig).stops, before.stops + 1, "one stop");
    assert_eq!(tool_lives(&rig, 2, "accepted"), format!("resume {id}"));
    names_lost_work(&words(&out));
    for text in last_told(&rig) {
        names_lost_work(&text);
    }
}

#[test]
fn background_work_is_stopped_only_when_a_lead_accepts_its_loss() {
    let (rig, id) = conversation("peer-shell");
    age_start(&rig, OLD);
    shows(&rig, SHELL, SHELL_ROW);
    let (before, pid) = (facts(&rig), tool_pid(&rig));
    let out = restart(&rig, &rig.tool.pane, WHY);
    let command = asks_for(&out, WHY, &["--interrupt"]);
    assert!(
        out.2.to_lowercase().contains("background"),
        "what runs: {}",
        out.2
    );
    assert_eq!(facts(&rig), before, "nothing was stopped");
    tool_lives(&rig, 1, "the refused restart");
    assert_eq!(tool_pid(&rig), pid, "the same tool");

    let out = repeat(&rig, &rig.tool.pane, &command);
    succeeded(&out);
    assert_eq!(tool_lives(&rig, 2, "accepted"), format!("resume {id}"));
    names_lost(&words(&out), &["background"]);
    for text in last_told(&rig) {
        names_lost(&text, &["background"]);
    }
}

/// The caller found an idle seat and waits for another operation. What counts is
/// the screen at its stop.
#[test]
fn a_turn_that_begins_while_the_restart_waits_at_the_lock_is_not_stopped() {
    let rig = plain("peer-turn-late");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let lock = hold_lifecycle(&rig);
    let mut child = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--reason", WHY]),
    )
    .spawn()
    .expect("the restart");
    waits_at_the_lock(&rig, &mut child);
    shows_turn(&rig);
    drop(lock);
    let out = said(&child.wait_with_output().expect("the restart ends"));
    asks_for(&out, WHY, &["--interrupt"]);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    tool_lives(&rig, 1, "the refused restart");
}

/// A limit, a dialog, a screen that ae cannot read and an idle one: the command is
/// for these, and no flag stands in the way.
#[test]
fn a_screen_that_shows_no_running_work_needs_no_flag() {
    let rig = plain("peer-screens");
    for (count, (why, frame, end)) in (2..).zip([
        (
            "the limit menu",
            include_str!("../fixtures/claude-limit-menu/claude-limit-menu-39col.txt"),
            "Enter to confirm · Esc to cancel",
        ),
        (
            "the limit after its menu",
            include_str!(
                "../fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
            ),
            "(shift+tab to cycle)",
        ),
        ("a dialog", QUESTION, "enter to confirm · esc to exit"),
        (
            "a screen of no known shape",
            "loading 1 shell\nesc to interrupt\n",
            "esc to interrupt",
        ),
        (
            "ended background work",
            include_str!(
                "../fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
            ),
            "⏵⏵ bypass permissions on",
        ),
    ]) {
        age_start(&rig, OLD);
        shows(&rig, frame, end);
        let out = restart(&rig, &rig.tool.pane, WHY);
        assert_eq!(out.0, Some(0), "{why}: {}", words(&out));
        tool_lives(&rig, count, why);
    }
}

/// A limited turn as Claude 2.1.296 draws it, without the hint row of its notice.
const LIMITED: &str = "\
❯ say hi
  ⎿  You've hit your weekly limit · resets 1am (Europe/Berlin)

⏺ Usage limit reached · continuing automatically at 1am · esc to cancel

✻ Churned for 0s · done 10:22 AM";

/// What Claude draws below its box while the limit stands.
const LIMIT_FOOTER: &str = "  ⚠ Usage limit reached · limit resets 1am
    Continuing automatically at 1am · esc to cancel · /usage-credits to continue now";

/// The screen of a running shell with a limited turn: the newest turn when the limit
/// `stands`, else one that a later turn left behind. ae reads a limit on both.
fn shows_limit_and_shell(rig: &Rig, stands: bool) {
    use ae::watchdog::{LimitStanding, limit_notice, limit_standing};

    let rows: Vec<&str> = SHELL.lines().collect();
    let (turn, input, status) = (
        rows[6..13].join("\n"),
        rows[19..22].join("\n"),
        rows[22..].join("\n"),
    );
    assert!(
        turn.contains("RUNBG1") && turn.contains("1 shell still running"),
        "SETUP: the turn that started the shell: {turn}"
    );
    let frame = if stands {
        format!("{turn}\n\n{LIMITED}\n\n{input}\n{LIMIT_FOOTER}\n{status}")
    } else {
        format!("{LIMITED}\n\n{turn}\n\n{input}\n{status}")
    };
    shows(rig, &frame, SHELL_ROW);
    let drawn = screen(rig);
    assert!(
        limit_notice(&drawn, "claude").is_some(),
        "SETUP: a limit is in view: {drawn}"
    );
    assert_eq!(
        limit_standing(&drawn, "claude") == LimitStanding::Stands,
        stands,
        "SETUP: whether it stands: {drawn}"
    );
}

/// The limit is over. A later turn started the shell, and a restart would end it.
#[test]
fn an_old_limit_row_does_not_hide_the_background_work_after_it() {
    let rig = plain("peer-limit-old");
    age_start(&rig, OLD);
    shows_limit_and_shell(&rig, false);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    asks_for(&out, WHY, &["--interrupt"]);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    tool_lives(&rig, 1, "the refused restart");
}

/// The command is for a seat at its limit, whatever still runs behind it.
#[test]
fn a_limit_that_stands_needs_no_flag_even_with_background_work() {
    let rig = plain("peer-limit-now");
    age_start(&rig, OLD);
    shows_limit_and_shell(&rig, true);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 2, "the restart at the limit");
}

/// The last screen of a dead tool still shows its turn. Nothing runs there.
#[test]
fn a_dead_tool_behind_the_screen_of_its_turn_needs_no_flag() {
    let rig = plain("peer-turn-dead");
    age_start(&rig, OLD);
    shows_turn(&rig);
    assert!(signal("-KILL", &tool_pid(&rig)), "SETUP: kill the tool");
    let pane = row(&rig, "main_pane");
    let front = [
        "display-message",
        "-p",
        "-t",
        &pane,
        "#{pane_current_command}",
    ];
    wait_for("the end of the tool", || {
        rig.tmux(&front).trim() != "claude"
    });
    assert!(
        live(&rig).is_some() && screen(&rig).contains(TURN_ROW),
        "SETUP: the session stands with the old screen: {}",
        screen(&rig)
    );
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 2, "after the dead tool");
}

/// tmux keeps the screen of a dead pane under `remain-on-exit`. Here the tool was the
/// pane's own program, so its turn is the last thing the pane shows. The shim lets the
/// probe name the dead process, so only the proof that the pane is dead speaks for it.
#[test]
fn a_dead_pane_that_still_shows_a_turn_needs_no_flag() {
    use ae::harness_state::{HarnessState, classify};
    use ae::{inventory::ServerId, meta::Selector};

    let (rig, id) = conversation("peer-pane-dead");
    age_start(&rig, OLD);
    let (pane, bin) = (row(&rig, "main_pane"), rig.root.join("bin"));
    // Without a format, tmux adds no line of its own to the kept screen.
    for (option, value) in [("remain-on-exit", "on"), ("remain-on-exit-format", "")] {
        rig.tmux(&["set-option", "-w", "-t", &pane, option, value]);
    }
    let home = format!(
        "CLAUDE_CONFIG_DIR={}",
        rig.root.join("claude-home").display()
    );
    let line = format!("exec {0}/claude {0}/claude.pl --resume {id}", bin.display());
    let dir = row(&rig, "work_dir");
    rig.tmux(&[
        "respawn-pane",
        "-k",
        "-c",
        &dir,
        "-e",
        &home,
        "-t",
        &pane,
        &line,
    ]);
    wait_for("the tool as the pane's program", || opened(&rig).len() == 2);
    shows_turn(&rig);
    let pid = tool_pid(&rig);
    assert!(signal("-KILL", &pid), "SETUP: kill the tool");
    let dead = ["display-message", "-p", "-t", &pane, "#{pane_dead}"];
    wait_for("the dead pane", || rig.tmux(&dead).trim() == "1");
    let kept = screen(&rig);
    assert_eq!(
        classify(&kept, ae::tool::ToolKind::Claude),
        HarnessState::Busy,
        "SETUP: the dead pane shows a running turn: {kept}"
    );
    fs::write(shim(&rig).join("dead-pid"), &pid).expect("name the dead process");
    let server = ServerId::Selected(Selector::Socket(rig.socket.clone()));
    let probe = private(helper(&shim(&rig).join("tmux")), &rig, None)
        .args(ae::tmux::pane_probe_args(&server, &pane))
        .output()
        .expect("the probe through the shim");
    assert_eq!(
        String::from_utf8_lossy(&probe.stdout).trim(),
        format!("{pid} | claude"),
        "SETUP: ae's probe names the dead process"
    );
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 3, "after the dead pane");
}

/// The watchdog's witness names this pane, this tool start and the frame `drawn`, now.
fn witnessed(rig: &Rig, drawn: &str) {
    use ae::harness_state::{FrozenWitness, encode_frozen};

    let pane = row(rig, "main_pane");
    let witness = encode_frozen(&FrozenWitness {
        pane: pane.clone(),
        start: format!("main:{}:{}", row(rig, "launch_id.main"), tool_pid(rig)),
        digest: ae::watchdog::capture_digest(drawn),
        observed: Timestamp::now().epoch(),
    })
    .expect("SETUP: a witness");
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_frozen", &witness]);
}

/// The counter of this Codex turn moves, so the restart would stop running work. The
/// witness is right about the pane, the tool and the first frame that ae reads: the
/// counter stands still until ae asks for the witness, and ae gets it when the pane
/// shows another count. So only the second frame speaks for the turn.
#[test]
fn a_moving_counted_turn_is_not_stopped_without_the_flag() {
    use ae::harness_state::counted_busy;

    let rig = idle_codex("peer-moving");
    age_start(&rig, OLD);
    let before = facts(&rig);

    arm(&rig, "still");
    shows(&rig, &turning(CODEX_TURN, "(5m 03s"), CODEX_ROW);
    let drawn = screen(&rig);
    assert!(
        counted_busy(&drawn, ae::tool::ToolKind::Codex),
        "SETUP: a counted turn: {drawn}"
    );
    witnessed(&rig, &drawn);
    assert!(
        shim(&rig).join("still").exists() && screen(&rig) == drawn,
        "SETUP: the counter stands still before the restart"
    );
    let out = accept_new_conversation(&rig);
    assert!(
        shim(&rig).join("moved").exists(),
        "SETUP: the counter went on before ae got the witness"
    );
    asks_for(&out, WHY, &["--interrupt", "--new-conversation"]);
    assert_eq!(facts(&rig), before, "the moving turn was not stopped");
}

/// The watchdog's witness says that the counter of this Codex turn stands still.
#[test]
fn a_frozen_turn_with_a_valid_witness_needs_no_flag() {
    use ae::harness_state::counted_busy;

    let rig = idle_codex("peer-frozen");
    age_start(&rig, OLD);
    let before = facts(&rig);

    shows(&rig, CODEX_TURN, "(5m 03s • esc to interrupt)");
    let drawn = screen(&rig);
    assert!(
        counted_busy(&drawn, ae::tool::ToolKind::Codex),
        "SETUP: a counted turn: {drawn}"
    );
    witnessed(&rig, &drawn);
    succeeded(&accept_new_conversation(&rig));
    assert_ne!(live(&rig), before.live, "the frozen tool was replaced");
}

/// A running orchestrator on the fake Codex. ae cannot know its conversation, so a
/// restart accepts that loss throughout.
pub(super) fn codex(tag: &str) -> Rig {
    codex_in(Rig::new(tag))
}

/// The same with a Codex that opens at its empty input box. ae waits up to 15 s for
/// that box after a first start and up to 45 s after a restart.
fn idle_codex(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    fs::write(
        rig.root.join("startup"),
        include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc"),
    )
    .expect("the first screen of the tool");
    codex_in(rig)
}

fn codex_in(rig: Rig) -> Rig {
    let root = rig.root.clone();
    let (tool, script) = (root.join("bin/codex"), root.join("bin/codex.pl"));
    executable(
        &script,
        &CODEX
            .replace("__SCREEN__", SCREEN)
            .replace("__ROOT__", &root.display().to_string()),
    );
    install_claude(&tool);
    fs::create_dir_all(root.join("codex-home")).expect("a home of the tool");
    let profile = format!(
        "\"CODEX_HOME={} {} {}\"",
        root.join("codex-home").display(),
        tool.display(),
        script.display()
    );
    let rig = started(rig, &profile);
    wait_for("the first start", || opened(&rig).len() == 1);
    rig
}

/// The box row of Claude's `frame` holds `draft`, whose further rows are indented as
/// the tool draws them.
fn typed(frame: &str, draft: &str) -> String {
    let mut rows: Vec<&str> = frame.lines().collect();
    let at = rows
        .iter()
        .rposition(|row| row.starts_with('❯'))
        .expect("SETUP: a box");
    let text = format!("❯\u{a0}{}", draft.replace('\n', "\n  "));
    rows[at] = &text;
    rows.join("\n")
}

/// The tool draws an empty box only when nothing waits there. A queued message or a
/// draft hides no turn.
#[test]
fn a_running_claude_turn_behind_a_filled_box_is_not_stopped() {
    let rig = plain("peer-draft-turn");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let draft = typed(&turning(TURN, "(1s"), "and then\nwrite it to a file");
    let mode = "⏵⏵ bypass permissions on";
    assert_eq!(draft.matches(mode).count(), 1, "SETUP: one mode row");
    let plan = draft.replace(mode, "⏸ plan mode on");
    for (why, frame, end) in [
        (
            "a queued message",
            include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc"),
            "auto mode on (shift+tab to cycle) · esc to interrupt",
        ),
        (
            "a draft of two rows",
            draft.as_str(),
            "bypass permissions on (shift+tab to cycle) · esc to interrupt",
        ),
        (
            "a draft in plan mode",
            plan.as_str(),
            "⏸ plan mode on (shift+tab to cycle) · esc to interrupt",
        ),
    ] {
        shows(&rig, frame, end);
        let out = restart(&rig, &rig.tool.pane, WHY);
        assert_eq!(out.0, Some(1), "{why}: refused: {}", words(&out));
        asks_for(&out, WHY, &["--interrupt"]);
        assert_eq!(facts(&rig), before, "{why}: nothing was stopped");
    }
    tool_lives(&rig, 1, "the refused restarts");
}

#[test]
fn a_running_codex_turn_behind_a_draft_is_not_stopped() {
    let rig = codex("peer-codex-draft");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let pasted = include_str!("../fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc");
    let hint = " to queue message";
    let rows: Vec<&str> = pasted.lines().filter(|row| !row.contains(hint)).collect();
    assert_eq!(
        rows.len() + 1,
        pasted.lines().count(),
        "SETUP: one hint row"
    );
    let unhinted = rows.join("\n");
    // Codex words its status row freely.
    let word = "Working\u{1b}[0m";
    assert_eq!(pasted.matches(word).count(), 1, "SETUP: one status word");
    let reworded = pasted.replace(word, "Looking at the code.\u{1b}[0m");
    // The tool can draw a detail row below it.
    let status = " to interrupt)\u{1b}[0m\n";
    assert_eq!(pasted.matches(status).count(), 1, "SETUP: one status row");
    let detailed = pasted
        .replace(word, "Compacting context\u{1b}[0m")
        .replace(status, &format!("{status}  └ Making room to continue.\n"));
    // The preview of queued messages stands between the status row and the box.
    let queued = include_str!("../fixtures/codex-composer/codex-queued-0.174.0-80x30.esc");
    let empty = "\u{1b}[2mAsk Codex to do anything";
    assert_eq!(queued.matches(empty).count(), 1, "SETUP: one empty box");
    let queued = queued.replace(empty, "and then write it to a file");
    for (why, frame, end) in [
        (
            "a pasted draft",
            pasted,
            "GPT-6.2-Sol high · ~/projects/workspace/ae",
        ),
        (
            "a draft without the hint to queue it",
            unhinted.as_str(),
            "GPT-6.2-Sol high · ~/projects/workspace/ae",
        ),
        (
            "another status word",
            reworded.as_str(),
            "GPT-6.2-Sol high · ~/projects/workspace/ae",
        ),
        (
            "a detail row below the status row",
            detailed.as_str(),
            "GPT-6.2-Sol high · ~/projects/workspace/ae",
        ),
        (
            "queued messages above the draft",
            queued.as_str(),
            "GPT-6.2-Sol high · /private/tmp/cs.eUA3FS/p",
        ),
        (
            "a draft of many rows",
            include_str!("../fixtures/codex-composer/codex-working-draft-framed-0.180.0-80x30.esc"),
            "GPT-6.2 Sol high · /00000/",
        ),
    ] {
        shows(&rig, frame, end);
        let out = accept_new_conversation(&rig);
        assert_eq!(out.0, Some(1), "{why}: refused: {}", words(&out));
        asks_for(&out, WHY, &["--interrupt", "--new-conversation"]);
        assert_eq!(facts(&rig), before, "{why}: nothing was stopped");
    }
}

/// The words of a running turn prove one only where Claude itself draws them, in the
/// mode row below its box.
#[test]
fn the_words_of_a_claude_turn_elsewhere_on_the_screen_need_no_flag() {
    let idle = include_str!(
        "../fixtures/harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-80x23.txt"
    );
    let mode = "⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt";
    let quoted: Vec<&str> = TURN.lines().skip(18).collect();
    assert!(
        quoted[0].starts_with('─') && quoted[quoted.len() - 1].contains(mode),
        "SETUP: a whole box of a running turn: {quoted:?}"
    );
    let choice = "    Change login\n";
    assert_eq!(QUESTION.matches(choice).count(), 1, "SETUP: a choice");
    let rig = plain("peer-draft-words");
    for (count, (why, frame, end)) in (2..).zip([
        (
            "the transcript quotes a box",
            format!("{}\n\n{}", quoted.join("\n"), typed(idle, "what is this?")),
            "❯\u{a0}what is this?",
        ),
        (
            "the draft holds the mode row",
            typed(idle, &format!("what is this?\n{mode}")),
            mode,
        ),
        (
            "a dialog holds the mode row",
            QUESTION.replace(choice, &format!("{choice}  {mode}\n")),
            "enter to confirm · esc to exit",
        ),
    ]) {
        age_start(&rig, OLD);
        shows(&rig, &frame, end);
        assert!(screen(&rig).contains(mode), "SETUP: {why}");
        let out = restart(&rig, &rig.tool.pane, WHY);
        assert_eq!(out.0, Some(0), "{why}: {}", words(&out));
        tool_lives(&rig, count, why);
    }
}

/// For Codex the place is the row directly above its box.
#[test]
fn the_words_of_a_codex_turn_elsewhere_on_the_screen_need_no_flag() {
    let working = "• Working (19s • esc to interrupt)";
    let rule = "─".repeat(80);
    let foot = "  GPT-6.2-Sol high · ~/projects/workspace/ae · main";
    let rig = Rig::new("peer-codex-words");
    let start = include_str!("../fixtures/codex-start/codex-ready-0.180.0-39x23.esc");
    fs::write(rig.root.join("startup"), start).expect("a ready box with a different footer");
    let rig = codex_in(rig);
    for (why, frame, end) in [
        (
            "the transcript quotes the row",
            format!(
                "{working}\n\n• That row was a quote.\n\n{rule}\n› fix the bug\n{rule}\n{foot}"
            ),
            foot,
        ),
        (
            "the draft holds the row",
            format!("• Done.\n\n{rule}\n› what is this?\n  {working}\n  fix it\n{rule}\n{foot}"),
            foot,
        ),
        (
            "a dialog holds the row",
            format!(
                "  Would you like to run the following command?\n\n{working}\n\
                 › 1. Yes, proceed (y)\n  2. No (esc)\n\n\
                 \x20 Press enter to confirm or esc to cancel"
            ),
            "Press enter to confirm or esc to cancel",
        ),
    ] {
        age_start(&rig, OLD);
        shows(&rig, &frame, end);
        assert!(screen(&rig).contains(working), "SETUP: {why}");
        let (before, count) = (live(&rig), opened(&rig).len());
        let out = accept_new_conversation(&rig);
        assert_eq!(out.0, Some(0), "{why}: {}", words(&out));
        assert_ne!(live(&rig), before, "{why}: the orchestrator restarted");
        wait_for("the next start", || opened(&rig).len() == count + 1);
    }
}

/// The newest turn ended at its limit, so nothing is lost, whatever the mode row says.
#[test]
fn a_limit_that_stands_needs_no_flag_even_with_the_words_of_a_turn() {
    use ae::watchdog::{LimitStanding, limit_standing};

    let rig = plain("peer-limit-mode");
    age_start(&rig, OLD);
    let rule = "─".repeat(80);
    let status = TURN.lines().skip(21).collect::<Vec<_>>().join("\n");
    shows(
        &rig,
        &format!("{LIMITED}\n\n{rule}\n❯\u{a0}\n{rule}\n{LIMIT_FOOTER}\n{status}"),
        TURN_ROW,
    );
    let drawn = screen(&rig);
    assert_eq!(
        limit_standing(&drawn, "claude"),
        LimitStanding::Stands,
        "SETUP: a limit that stands: {drawn}"
    );
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    tool_lives(&rig, 2, "the restart at the limit");
}

/// ae's record names no conversation, `pending` or no row at all.
fn forget_conversation(rig: &Rig, known: Option<&str>) {
    ae::meta::rewrite(&role_dir(rig), "harness_session.main", known)
        .expect("the recorded conversation");
}

/// Whichever flag a lead gives first, one refusal is enough to learn the rest.
#[test]
fn one_refusal_names_every_flag_that_the_restart_needs() {
    for (cause, turn) in [("pending", true), ("store", false), ("other", true)] {
        let (rig, id) = conversation(&format!("peer-both-{cause}"));
        age_start(&rig, OLD);
        match cause {
            "pending" => forget_conversation(&rig, Some("pending")),
            "store" => break_store(&rig),
            _ => goes_on_in(&rig, ELSEWHERE, "none"),
        }
        if turn {
            shows_turn(&rig);
        } else {
            shows(&rig, SHELL, SHELL_ROW);
        }
        let before = facts(&rig);
        let mut command = Vec::new();
        for tail in [
            &["--reason", WHY] as &[&str],
            &["--reason", WHY, "--interrupt"],
            &["--reason", WHY, "--new-conversation"],
        ] {
            let out = run(&rig, Some(&rig.tool.pane), &restart_words(tail));
            command = asks_for(&out, WHY, &["--interrupt", "--new-conversation"]);
            assert_eq!(facts(&rig), before, "{cause} {tail:?}: nothing was stopped");
        }
        succeeded(&repeat(&rig, &rig.tool.pane, &command));
        let last = tool_lives(&rig, 2, cause);
        if cause == "other" {
            // Only the live conversation is given up. ae can read the recorded one.
            assert_eq!(last, format!("resume {id}"), "{cause}");
        } else {
            assert!(last.starts_with("new "), "{cause}: opened as {last}");
        }
    }
}

/// A turn can end between the refusal and the next call, and nobody remembers an
/// order of flags.
#[test]
fn the_flags_go_in_either_order_and_do_no_harm_on_an_idle_seat() {
    let rig = plain("peer-flags");
    for (count, flags) in (2..).zip([
        &["--interrupt"] as &[&str],
        &["--interrupt", "--new-conversation"],
        &["--new-conversation", "--interrupt"],
    ]) {
        age_start(&rig, OLD);
        let tail = [&["--reason", WHY][..], flags].concat();
        let out = run(&rig, Some(&rig.tool.pane), &restart_words(&tail));
        assert_eq!(out.0, Some(0), "{flags:?}: {}", words(&out));
        tool_lives(&rig, count, &format!("{flags:?}"));
    }
}

/// The newest notice says that a new conversation started.
fn new_conversation_is_told(rig: &Rig, why: &str) {
    let notice = notices(rig).pop().expect("a notice").to_lowercase();
    assert!(
        notice.contains("new conversation") || notice.contains("fresh conversation"),
        "{why}: a new conversation started: {notice}"
    );
}

#[test]
fn a_running_seat_without_a_known_conversation_is_stopped_only_when_a_lead_accepts_it() {
    let (rig, _) = conversation("peer-conv-pending");
    for (count, known) in (2..).zip([Some("pending"), None]) {
        age_start(&rig, OLD);
        forget_conversation(&rig, known);
        let before = facts(&rig);
        let out = restart(&rig, &rig.tool.pane, WHY);
        let command = asks_for(&out, WHY, &["--new-conversation"]);
        assert!(has_word(&out.2, &["conversation"]), "why: {}", out.2);
        assert_eq!(facts(&rig), before, "{known:?}: nothing was stopped");

        succeeded(&repeat(&rig, &rig.tool.pane, &command));
        let last = tool_lives(&rig, count, &format!("{known:?}"));
        assert!(last.starts_with("new "), "{known:?}: opened as {last}");
        assert_eq!(
            notices(&rig).len(),
            before.notices + 1,
            "{known:?}: a notice of its own"
        );
        new_conversation_is_told(&rig, &format!("{known:?}"));
    }
}

/// ae itself leaves the id of this tool pending, and its screen has no known shape.
#[test]
fn a_tool_whose_conversation_ae_never_learns_needs_the_same_acceptance() {
    let rig = started(Rig::new("peer-conv-never"), RAW);
    age_start(&rig, OLD);
    let before = facts(&rig);
    let out = restart(&rig, &rig.tool.pane, WHY);
    let command = asks_for(&out, WHY, &["--new-conversation"]);
    assert_eq!(facts(&rig), before, "nothing was stopped");
    succeeded(&repeat(&rig, &rig.tool.pane, &command));
    assert_ne!(live(&rig), before.live, "the orchestrator restarted");
}

#[test]
fn a_stopped_seat_without_a_known_conversation_starts_and_the_owner_is_told() {
    let (rig, _) = conversation("peer-conv-unknown");
    for (count, known) in (2..).zip([Some("pending"), None]) {
        stop_role(&rig);
        forget_conversation(&rig, known);
        let told = notices(&rig).len();
        succeeded(&restart(&rig, &rig.tool.pane, WHY));
        let last = tool_lives(&rig, count, &format!("{known:?}"));
        assert!(last.starts_with("new "), "{known:?}: opened as {last}");
        assert_eq!(notices(&rig).len(), told + 1, "{known:?}: one notice");
        new_conversation_is_told(&rig, &format!("{known:?}"));
    }
}

/// Old rows before the damage prove nothing about the damaged one. An old row
/// behind it does, and so does a write time of the journal that is old or lies in
/// the future.
#[test]
fn a_damaged_row_blocks_only_while_it_could_hide_a_fresh_claim() {
    let rig = plain("peer-damaged");
    let server = server_start(&rig);
    age_start(&rig, OLD);
    let old = fs::read_to_string(journal(&rig)).expect("the journal");
    fs::write(journal(&rig), format!("{DAMAGED}\n{old}")).expect("damage the journal");
    let first = live(&rig);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    let next = live(&rig);
    assert_ne!(next, first, "an old row follows the damage");

    age_start(&rig, OLD);
    let old = fs::read_to_string(journal(&rig)).expect("the journal");
    fs::write(journal(&rig), format!("{old}{DAMAGED}\n")).expect("damage the journal");
    age_file(&journal(&rig), -3600, server);
    succeeded(&restart(&rig, &rig.tool.pane, WHY));
    assert_ne!(live(&rig), next, "a write time in the future");

    // A closed row, and one left unfinished as a crash does.
    for end in ["\n", ""] {
        age_start(&rig, OLD);
        let old = fs::read_to_string(journal(&rig)).expect("the journal");
        fs::write(journal(&rig), format!("{old}{DAMAGED}{end}")).expect("damage the journal");
        let before = facts(&rig);
        let out = restart(&rig, &rig.tool.pane, WHY);
        let line = refused(&out).to_lowercase();
        assert!(
            ["again", "retry", "wait"]
                .iter()
                .any(|word| line.contains(word)),
            "{end:?}: the way on: {line}"
        );
        assert_eq!(facts(&rig), before, "{end:?}: nothing was stopped");

        age_file(&journal(&rig), EXPIRED, server);
        succeeded(&restart(&rig, &rig.tool.pane, WHY));
        assert_ne!(live(&rig), before.live, "{end:?}: an old write time");
    }
}

/// A clock that was set back leaves times ahead of now.
#[test]
fn a_claim_and_a_start_in_the_future_block_nobody() {
    let rig = plain("peer-future");
    let second = colead(&rig);
    let server = server_start(&rig);
    age_start(&rig, OLD);
    unfinished_claim(&rig, &rig.tool.pane, WHY);
    let first = live(&rig);
    age_file(&journal(&rig), -3600, server);
    succeeded(&restart(&rig, &second, OTHER_WHY));
    let next = live(&rig);
    assert_ne!(next, first, "a claim in the future");

    age_tmux(&rig, -3600);
    age_file(&journal(&rig), -3600, server);
    succeeded(&restart(&rig, &second, OTHER_WHY));
    assert_ne!(live(&rig), next, "a start in the future");
}

/// The owner's stored words, as the chat hands them to the lead pair.
fn owner_input(rig: &Rig, text: &str) -> String {
    let dir = rig.tool.dir.clone();
    let meta = fs::read(dir.join("meta")).expect("caller meta");
    let uuid = ae::meta::first_value(&meta, "session_id").expect("caller uuid");
    let target = Target {
        session: rig.home.clone(),
        session_id: String::from_utf8_lossy(uuid).into_owned(),
        dir,
        pair: vec!["lead".to_owned(), "colead".to_owned()],
        seat: Some("lead".to_owned()),
    };
    let origin = Origin {
        update_id: 301,
        date: Timestamp::now().epoch(),
        from_id: "42".to_owned(),
    };
    let chat = SharedChat {
        root: rig.root.clone(),
        echoes: Echoes::default(),
    };
    let sent = chat.submit(&target, text, &origin);
    assert!(
        matches!(sent, Submitted::Sent { .. } | Submitted::Unconfirmed { .. }),
        "SETUP: the owner's words: {sent:?}"
    );
    origin.request_id()
}

/// Whether the process `pid` has the file `path` open, by the kernel's own list.
fn has_open(pid: u32, path: &Path) -> bool {
    if Path::new("/proc/self/fd").exists() {
        return fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|mut entries| {
            entries.any(|entry| {
                entry.is_ok_and(|entry| fs::read_link(entry.path()).is_ok_and(|at| at == path))
            })
        });
    }
    let listed = helper_by_name("/usr/sbin/lsof")
        .args(["-a", "-p", &pid.to_string(), "-Fn"])
        .output()
        .expect("SETUP: a list of open files");
    String::from_utf8_lossy(&listed.stdout).contains(&*path.to_string_lossy())
}

/// `child` waits at the lifecycle lock, which another process holds: it keeps the
/// lock file open, in five looks in a row.
pub(super) fn waits_at_the_lock(rig: &Rig, child: &mut OwnedChild) {
    let lock = fs::canonicalize(rig.root.join("sessions/.lifecycle.orchestrator.lock"))
        .expect("the lifecycle lock");
    let until = Instant::now() + Duration::from_secs(10);
    let mut looks = 0;
    while looks < 5 {
        assert!(
            Instant::now() < until && matches!(child.try_wait(), Ok(None)),
            "SETUP: the caller never waited at the lifecycle lock"
        );
        std::thread::sleep(Duration::from_millis(50));
        looks = if has_open(child.id(), &lock) {
            looks + 1
        } else {
            0
        };
    }
}

/// The phone is often the owner's only way, so the owner's order goes on.
#[test]
fn the_owners_restart_stops_a_tool_in_another_conversation_and_names_it() {
    let (rig, _) = conversation("peer-owner-other");
    goes_on_in(&rig, ELSEWHERE, "none");
    let id = owner_input(&rig, "restart the orchestrator");
    let before = live(&rig);
    let tail = restart_words(&["--owner-input", &id]);
    succeeded(&run(&rig, Some(&rig.tool.pane), &tail));
    let after = live(&rig);
    assert!(after.is_some() && after != before, "it was restarted");
    tool_lives(&rig, 2, "the owner's restart");
    live_conversation_is_told(&rig);
}

/// The owner's order carries no flags. A form with one spends nothing.
#[test]
fn the_owners_restart_needs_no_flag_for_running_work_or_an_unknown_conversation() {
    for (tag, known) in [
        ("peer-owner-turn", Some("pending")),
        ("peer-owner-shell", None),
    ] {
        let (rig, _) = conversation(tag);
        let id = owner_input(&rig, "restart the orchestrator");
        forget_conversation(&rig, known);
        if known.is_some() {
            shows_turn(&rig);
        } else {
            shows(&rig, SHELL, SHELL_ROW);
        }
        let before = facts(&rig);
        for flag in ["--interrupt", "--new-conversation"] {
            let tail = restart_words(&["--owner-input", &id, flag]);
            let out = run(&rig, Some(&rig.tool.pane), &tail);
            assert_eq!(out.0, Some(2), "{tag} {flag}: {}", words(&out));
        }
        assert_eq!(facts(&rig), before, "{tag}: nothing was stopped");
        let tail = restart_words(&["--owner-input", &id]);
        succeeded(&run(&rig, Some(&rig.tool.pane), &tail));
        tool_lives(&rig, 2, tag);
    }
}

#[test]
fn the_owners_restart_starts_an_orchestrator_that_died_before_the_lock() {
    let rig = plain("peer-owner-died");
    let id = owner_input(&rig, "restart the orchestrator");
    let before = live(&rig);
    let lock = hold_lifecycle(&rig);
    let mut child = command(
        &rig,
        Some(&rig.tool.pane),
        &restart_words(&["--owner-input", &id]),
    )
    .spawn()
    .expect("the owner's restart");
    waits_at_the_lock(&rig, &mut child);
    rig.tmux(&["kill-session", "-t", "=orchestrator"]);
    drop(lock);
    let out = said(&child.wait_with_output().expect("the owner's restart ends"));
    succeeded(&out);
    let after = live(&rig);
    assert!(after.is_some() && after != before, "the orchestrator runs");
}

#[test]
fn the_second_lead_at_a_stopped_orchestrator_hears_that_it_already_runs() {
    let rig = plain("peer-stopped-race");
    let second = colead(&rig);
    stop_role(&rig);
    let before = facts(&rig);
    arm(&rig, "hold-new");
    let tail = restart_words(&["--reason", WHY]);
    let won = command(&rig, Some(&rig.tool.pane), &tail)
        .spawn()
        .expect("the first lead");
    let held = shim(&rig).join("held-new");
    wait_for("the first lead inside its start", || held.exists());
    let mut lost = command(&rig, Some(&second), &tail)
        .spawn()
        .expect("the second lead");
    waits_at_the_lock(&rig, &mut lost);
    fs::remove_file(&held).expect("release the first lead");

    succeeded(&said(&won.wait_with_output().expect("the first lead ends")));
    let out = said(&lost.wait_with_output().expect("the second lead ends"));
    let text = words(&out).to_lowercase();
    assert!(
        text.contains("already run") && !text.contains("fail"),
        "it already runs, and that is no failure: {text}"
    );
    assert_eq!(facts(&rig).starts, before.starts + 1, "exactly one start");
    let told = notices(&rig);
    assert!(
        told.iter()
            .all(|notice| !notice.to_lowercase().contains("fail")),
        "no failure notice: {told:?}"
    );
}

#[test]
fn the_help_and_the_reference_name_both_flags_and_the_limit_of_the_proof() {
    let help = said(
        &ae()
            .args([ROLE, "--help"])
            .stdin(Stdio::null())
            .output()
            .expect("the help"),
    );
    let text = include_str!("../../docs/reference/commands.md");
    let from = text
        .find("\n### `ae orchestrator --restart --reason ")
        .expect("the section of the lead's restart");
    let section = &text[from + 1..];
    let section = &section[..section.find("\n### ").expect("the next section")];
    for (place, text) in [("help", words(&help).as_str()), ("reference", section)] {
        for flag in ["--interrupt", "--new-conversation"] {
            assert!(text.contains(flag), "{place}: {flag}");
        }
    }
    let flat = section.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence = flat
        .split_inclusive(". ")
        .find(|sentence| sentence.contains("security boundary"))
        .unwrap_or_else(|| panic!("the limit of the proof: {flat}"));
    for word in ["environment", "pane", "same user"] {
        assert!(sentence.contains(word), "{word}: {sentence}");
    }
}

mod draftturn_spec;
mod peermove_spec;
