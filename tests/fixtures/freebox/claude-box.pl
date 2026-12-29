#!/usr/bin/perl
# The input box of Claude Code 2.1.358, as its recorded frames show it. A text wraps in the width
# of the pane less four columns. The box grows to half the pane height less five rows, three at
# least. A longer text scrolls: the last rows stay, the row with the prompt sign goes, and the
# upper rule counts the hidden rows. A paste of three line breaks or 801 characters folds to a
# chip. The first test of tests/it/freebox_spec.rs holds this drawing to recorded frames.
#
# Files beside CONTROL: `.swallow` keeps the text in the box when Enter comes, `.pasted` is the
# last paste, and `.replace` is a new text for the box.
use strict;
use warnings;
my ($received, $enters, $control) = @ARGV;
$0 = 'claude';    # the process table names this one tool
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";    # a paste comes in brackets
my ($height, $width) = (24, 80);
my $resized = 1;
$SIG{WINCH} = sub { $resized = 1 };
my ($text, $chip, $folded, $pasting) = ('', '', '', 0);

sub append {
    my ($file, $bytes) = @_;
    open(my $out, '>>:raw', $file) or die "$file: $!";
    print $out $bytes;
    close($out) or die "$file: $!";
}

# The client's own wrap: the blank before a word that no longer fits is not drawn. A word wider
# than a row starts on this one, unless a new row saves a break, and is cut at the edge.
sub wrap {
    my ($line, $edge) = @_;
    my @rows = ('');
    my $first = 1;
    for my $word (split / /, $line, -1) {
        if (!$first) {
            push @rows, '' if length($rows[-1]) >= $edge;
            $rows[-1] .= ' ';
        }
        $first = 0;
        my ($size, $used) = (length($word), length($rows[-1]));
        if ($size > $edge) {
            push @rows, ''
                if int(($size - 1) / $edge) < 1 + int(($size - ($edge - $used) - 1) / $edge);
            for my $letter (split //, $word) {
                push @rows, '' if length($rows[-1]) >= $edge;
                $rows[-1] .= $letter;
            }
            next;
        }
        push @rows, '' if $used + $size > $edge && $used && $size;
        $rows[-1] .= $word;
    }
    s/^ // for @rows[1 .. $#rows];
    return @rows;
}

sub draw {
    if ($resized) {
        $resized = 0;
        my ($rows, $columns) = split ' ', `stty size 2>/dev/null`;
        ($height, $width) = ($rows, $columns) if $rows && $columns;
    }
    my $shown = $text;
    utf8::decode($shown);
    my @rows = map { wrap($_, $width - 4) } split /\n/, $shown, -1;
    @rows = ('') unless @rows;
    $rows[0] = "\x{276f}\x{a0}$rows[0]";
    $_ = "  $_" for @rows[1 .. $#rows];
    my $room = int($height / 2) - 5;
    $room = 3 if $room < 3;
    my $hidden = @rows > $room ? @rows - $room : 0;
    splice(@rows, 0, $hidden);
    my $rule = "\x{2500}";
    my $more = "\x{2191} $hidden more";
    my $top = $hidden
        ? "\e[38;5;244m" . $rule x 3 . "\e[39m \e[38;5;248m$more\e[39m \e[38;5;244m"
            . $rule x ($width - 5 - length($more)) . "\e[39m"
        : "\e[38;5;244m" . $rule x $width . "\e[39m";
    my $screen = join "\r\n", "\x{273b} Worked \x{b7} done in 1s", '', $top, @rows,
        "\e[38;5;244m" . $rule x $width . "\e[39m", "  \x{1f9e0} fake context",
        "  \x{23f5}\x{23f5} bypass permissions on";
    utf8::encode($screen);
    print "\e[H\e[2J$screen";
}

draw();
while (1) {
    draw() if $resized;
    if (-e "$control.replace") {
        open(my $next, '<:raw', "$control.replace") or die;
        local $/;
        $text = <$next> // '';
        close($next);
        unlink("$control.replace") or die;
        draw();
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    my $byte;
    my $got = sysread(STDIN, $byte, 1);
    next if !defined $got && $!{EINTR};
    last unless $got;
    if (!$pasting && $byte eq "\x15") {    # Ctrl-U empties the box
        $text = '';
        draw();
        next;
    }
    if (!$pasting && $byte =~ /[\r\n]/) {
        append($enters, "enter\n");
        if (!-e "$control.swallow") {
            $text =~ s/\Q$chip\E/$folded/ if $chip ne '';
            append($received, $text);
            ($text, $chip) = ('', '');
        }
        draw();
        next;
    }
    $text .= $pasting && $byte eq "\r" ? "\n" : $byte;    # tmux pastes a line break as CR
    if ($text =~ s/\e\[200~(.*)\z/$1/s) { $pasting = 1; next; }
    if ($pasting) {
        next unless $text =~ s/\e\[201~\z//;
        $pasting = 0;
        unlink("$control.pasted");
        append("$control.pasted", $text);
        my $letters = $text;
        utf8::decode($letters);
        my $breaks = $letters =~ tr/\n//;
        if ($breaks > 2 || length($letters) > 800) {
            $folded = $text;
            $chip = $text = '[Pasted text #1' . ($breaks ? " +$breaks lines]" : ']');
        }
    }
    draw() unless $text =~ /\e(?:\[(?:2(?:0[01]?)?)?)?\z/;
}
