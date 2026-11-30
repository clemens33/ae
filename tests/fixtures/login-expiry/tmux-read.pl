#!/usr/bin/perl
use strict;
use warnings;

my $real = $ENV{LOGEXP_REAL_TMUX} or die 'missing real tmux path';
my $root = $ENV{LOGEXP_RIG} or die 'missing fixture root';
my $pane = $ENV{LOGEXP_PANE} or die 'missing target pane';
my $is_capture = 0;
my $is_target = 0;
my $styled = 0;
my $joined = 0;
for my $index (0 .. $#ARGV) {
    $is_capture = 1 if $ARGV[$index] eq 'capture-pane';
    $is_target = 1 if $ARGV[$index] eq '-t' && ($ARGV[$index + 1] // '') eq $pane;
    $styled = 1 if $ARGV[$index] eq '-e';
    $joined = 1 if $ARGV[$index] eq '-J';
}
if ($is_capture && $is_target) {
    my $kind = $styled ? 'styled' : 'plain';
    my $injected = -e "$root/fail-capture" || ($styled && -e "$root/fail-styled");
    open(my $trace, '>>', "$root/captures") or die "open captures: $!";
    print $trace "$kind joined=$joined fail=", ($injected ? 1 : 0), "\n";
    close($trace) or die "close captures: $!";
    exit 1 if $injected;
}
exec {$real} $real, @ARGV or die "exec tmux: $!";
