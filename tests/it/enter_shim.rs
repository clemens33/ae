//! A tmux shim that makes the moment a question is drawn causal (enterrest,
//! issue #224).
//!
//! It stands before tmux on the `PATH` of the run under test. It knows the
//! delivery under test by `ES_MARK` in the pasted buffer, so every other paste
//! of the same run passes untouched. After that paste, and after its first
//! Enter, it can paint a frozen frame straight onto the pane's terminal or stop
//! answering screen reads, before the sender's next command. Its trace is the
//! witness of the reads and Enters around the delivery.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build a private tmux shim and read its trace"
)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// `ES_SHOWN`: what the pane shows once the fake has drawn the marked paste.
/// `ES_PASTE` / `ES_ENTER` / `ES_CAPTURE`: `paint` or `blind`, applied right
/// after the marked paste, right after its first Enter (once `ES_GONE` has left
/// the screen), or before the first history read (`-J`) after that Enter, which
/// is the spawn linger's own.
const SCRIPT: &str = r#"#!/usr/bin/perl
use strict; use warnings;
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    my $opt = $ARGV[$i++];
    ++$i if $opt eq '-S' || $opt eq '-L' || $opt eq '-f';
}
my @global = @ARGV[0 .. $i - 1];
my $cmd = $ARGV[$i] // '';
my ($state, $blind) = ("$ENV{ES_DIR}/es.state", "$ENV{ES_DIR}/es.blind");
sub note {
    open my $f, '>>', "$ENV{ES_DIR}/es.trace" or die "setup: trace: $!";
    print $f "$_[0]\n" or die "setup: trace write: $!";
    close $f or die "setup: trace close: $!";
}
sub state {
    open my $f, '<', $state or return ('', 0, '');
    my @rows = <$f>;
    close $f;
    chomp @rows;
    return @rows;
}
sub keep {
    open my $f, '>', $state or die "setup: state: $!";
    print $f join("\n", @_), "\n";
    close $f or die "setup: state close: $!";
}
sub real {
    open my $out, '-|', $ENV{ES_TMUX}, @global, @_ or die "setup: tmux: $!";
    local $/;
    my $text = <$out> // '';
    close $out;
    return $text;
}
sub await_screen {
    my ($pane, $mark, $want) = @_;
    for (1 .. 1200) {
        my $shown = index(real('capture-pane', '-p', '-t', $pane), $mark) >= 0 ? 1 : 0;
        return 1 if $shown == $want;
        select(undef, undef, undef, 0.05);
    }
    note('await-timeout');
    return 0;
}
sub paint {
    my ($pane) = @_;
    open my $in, '<:raw', $ENV{ES_FRAME} or die "setup: frame: $!";
    my @rows = <$in>;
    close $in;
    s/\r?\n\z// for @rows;
    pop @rows while @rows && $rows[-1] !~ /\S/;
    my ($tty, $height) = split ' ', real('display-message', '-p', '-t', $pane, '#{pane_tty} #{pane_height}');
    open my $out, '>:raw', $tty or die "setup: tty $tty: $!";
    print $out "\e[H\e[2J", "\r\n" x ($height > @rows ? $height - @rows : 0), join("\r\n", @rows);
    close $out or die "setup: tty close: $!";
    real('clear-history', '-t', $pane);
    note('painted') if await_screen($pane, $ENV{ES_PROOF}, 1);
}
sub act {
    my ($what, $pane) = @_;
    paint($pane) if $what eq 'paint';
    if ($what eq 'blind') {
        open my $f, '>', $blind or die "setup: blind: $!";
        close $f;
    }
}
my ($pane) = map { $ARGV[$_ + 1] } grep { $ARGV[$_] eq '-t' } 0 .. $#ARGV - 1;
my ($phase, $reads, $seat) = state();
my $ours = $phase ne '' && defined $pane && $pane eq $seat;
if ($cmd eq 'capture-pane') {
    my $history = grep { $_ eq '-J' } @ARGV;
    if ($ours && $phase eq 'entered' && $history && !$reads) {
        keep($phase, ++$reads, $seat);
        act($ENV{ES_CAPTURE} // '', $pane);
    }
    if (-e $blind) { note('blind'); exit 1; }
    note($history ? 'history' : 'read') if $ours;
}
my $marked = 0;
if ($cmd eq 'paste-buffer') {
    my ($name) = map { $ARGV[$_ + 1] } grep { $ARGV[$_] eq '-b' } 0 .. $#ARGV - 1;
    $marked = defined $name && index(real('show-buffer', '-b', $name), $ENV{ES_MARK}) >= 0;
}
my $enter = $ours && $cmd eq 'send-keys' && $ARGV[-1] eq 'Enter';
if (!$marked && !$enter) { exec { $ENV{ES_TMUX} } $ENV{ES_TMUX}, @ARGV; die "setup: exec: $!"; }
system { $ENV{ES_TMUX} } $ENV{ES_TMUX}, @ARGV;
exit 1 if $?;
if ($marked) {
    note('paste');
    keep('pasted', 0, $pane);
    await_screen($pane, $ENV{ES_SHOWN}, 1);
    act($ENV{ES_PASTE} // '', $pane);
} else {
    note('enter');
    if ($phase eq 'pasted') {
        await_screen($pane, $ENV{ES_GONE}, 0) if defined $ENV{ES_GONE};
        keep('entered', 0, $seat);
        act($ENV{ES_ENTER} // '', $pane);
    }
}
exit 0;
"#;

/// The environment that puts the shim before tmux for a run whose scratch
/// directory is `scratch`, armed with `arms`.
pub(crate) fn envs(scratch: &Path, arms: &[(&str, &str)]) -> Vec<(String, String)> {
    let inherited = std::env::var_os("PATH").expect("setup: PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("setup: a real tmux");
    let bin = scratch.join("es-bin");
    std::fs::create_dir_all(&bin).expect("setup: shim directory");
    let path = bin.join("tmux");
    std::fs::write(&path, SCRIPT).expect("setup: shim");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("setup: executable shim");
    crate::warm::script(&path);
    let own = |key: &str, value: String| (key.to_owned(), value);
    let mut envs = vec![
        own(
            "PATH",
            format!("{}:{}", bin.display(), inherited.to_string_lossy()),
        ),
        own("ES_TMUX", real.display().to_string()),
        own("ES_DIR", scratch.display().to_string()),
    ];
    envs.extend(
        arms.iter()
            .map(|(key, value)| own(key, (*value).to_owned())),
    );
    envs
}

/// What the shim saw: `paste`, `read`, `history`, `enter`, `painted`, `blind`,
/// in order.
pub(crate) fn trace(scratch: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(scratch.join("es.trace")).expect("setup: the shim's trace");
    assert!(!text.contains("await-timeout"), "setup: {text}");
    text.lines().map(str::to_owned).collect()
}

/// The screen reads ahead of each Enter of the marked delivery, counted from its
/// paste or from the Enter before.
pub(crate) fn reads_before_each_enter(trace: &[String]) -> Vec<usize> {
    let mut counts = Vec::new();
    let mut reads = 0;
    for line in trace.iter().skip_while(|line| *line != "paste").skip(1) {
        match line.as_str() {
            "read" | "history" | "blind" => reads += 1,
            "enter" => counts.push(std::mem::take(&mut reads)),
            _ => {}
        }
    }
    counts
}

/// Ways to say that no Enter went out, or that the text was not submitted.
pub(crate) fn says_unsubmitted(said: &str) -> bool {
    let lower = said.to_lowercase();
    [
        "no enter was sent",
        "no enter sent",
        "enter was not sent",
        "enter was withheld",
        "enter withheld",
        "not submitted",
        "nothing was submitted",
        "staged unsent",
    ]
    .iter()
    .any(|words| lower.contains(words))
}
