#!/usr/bin/perl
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
if ($mode eq 'frame' || $mode eq 'chipfold') {
    open($wire, '>>', "$out.wire") or die;
    binmode($wire, ':raw');
}
sub record_wire {
    my ($bytes) = @_;
    return unless $mode eq 'frame' || $mode eq 'chipfold';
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
# A client draws a paste into its empty box, a line break as a row under the text
# column. A frame without an empty box, such as a panel or a draft, stays as it is.
# While `.frames-only` stands, the pane shows the given frames and nothing else.
sub fill_box {
    my ($screen, $paste) = @_;
    $paste =~ s/\n/\n  /g;
    my $style = qr/(?:\e\[[0-9;:]*m)*/;
    my $prompt = $kind eq 'codex' ? qr/$style\xe2\x80\xba$style / : qr/$style\xe2\x9d\xaf(?:\xc2\xa0| )/;
    # Nothing, the cursor alone, or a dim hint with or without the cursor on its first letter.
    my $empty = qr/(?:$style(?:\xc2\xa0|[ \t])*)*|(?:\e\[7m.\e\[0;2m|\e\[2m)[^\e]*$style[ \t]*/;
    my @rows = split /\n/, $screen, -1;
    for my $row (reverse @rows) {
        last if $row =~ s/^($prompt)$empty\r?\z/$1\e[0m$paste/;
    }
    return join "\n", @rows;
}
sub draw {
    my ($content) = @_;
    my $pasted = $_[1];
    # `chipfold` draws a pasted line break as these composers do, a row under
    # the text column, so a short paste can be proved.
    if ($mode eq 'chipfold') { $content =~ s/\n/\r\n  /g }
    else { $content =~ s/[\r\n]/ /g }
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
        $screen = fill_box($screen, $_[0])
            if $pasted && !$busy_spec && !$resubmit
            && !-e "$control.show-overview-paste" && !-e "$control.frames-only";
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
# `chipfold`: a long paste is drawn as one chip, its text kept behind it.
my $folded = '';
my $folded_chip = '';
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
    # `chipfold`: `.drain` is taken away once no input is left to read.
    if ($mode eq 'chipfold' && -e "$control.drain") {
        my $queued = '';
        vec($queued, fileno(STDIN), 1) = 1;
        unlink("$control.drain") or die if !(select($queued, undef, undef, 0.05) > 0);
    }
    if ($mode eq 'chipfold' && -e "$control.tidy") {
        $buf =~ s/^(\[Pasted Content \d+ chars\]).*\z/$1/s;
        unlink("$control.tidy") or die;
        draw($buf);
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
    if ($mode eq 'chipfold' && !$pasting && $ch eq "\e") {
        my $more = '';
        vec($more, fileno(STDIN), 1) = 1;
        if (!(select($more, undef, undef, 0.1) > 0)) {
            open(my $log, '>>', "$out.escapes") or die;
            print $log "escape\n";
            close($log);
            next;
        }
    }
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
        if ($mode eq 'chipfold') {
            open(my $log, '>>', "$out.pastes") or die;
            binmode($log);
            print $log $buf, "\0";
            close($log);
            if (length($buf) > 200 && $buf !~ /^\[Pasted Content /) {
                $folded = $buf;
                my $chars = () = $buf =~ /[^\x80-\xBF]/g;
                $folded_chip = "[Pasted Content $chars chars]";
                $buf = $folded_chip;
                # With `.beside` a person types next to the paste as it lands.
                $buf .= ' my own words' if -e "$control.beside";
            }
        }
        $buf .= ' HUMAN-DRAFT' if $mode eq 'humanafter' && !$human_done++;   # a human typed beside the FIRST paste
        if ($mode eq 'wsedit' && !$human_done++) { $buf =~ s/ LONG BODY/  LONG BODY/; }   # a human widened one space inside the pointer
        if ($mode eq 'partial' && !$human_done++) { $buf = substr($buf, 0, 120); }   # a human cut the pointer short
        draw($buf, 1) if $marker_secs == 0;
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
        if ($mode eq 'chipfold' && $buf =~ /^\[Pasted Content \d+ chars\]/) {
            # While `.stuck` stands the harness refuses a turn that is one chip
            # and keeps it; an Enter otherwise sends the text behind the chip,
            # with whatever stands beside it.
            if (-e "$control.stuck" && $buf =~ /\]$/) {
                draw($buf);
                next;
            }
            # A chip somebody typed stands for nothing but itself.
            $buf =~ s/^\Q$folded_chip\E/$folded/ if $folded_chip ne '';
        }
        if ($mode eq 'swallow') {
            draw($buf) if $marker_secs == 0;
            next;
        }
        # A test's own step at the submit: it ends before the box is drawn clear.
        if ($control && -e "$control.onsubmit") {
            system('sh', "$control.onsubmit") == 0 or die "onsubmit step failed";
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
