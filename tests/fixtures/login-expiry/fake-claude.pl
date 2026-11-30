use strict;
use warnings;

my $root = '__RIG__';
my $frame = "$root/frame";
my $marker = "$root/drawn.$$";
my $exit = "$root/__EXIT__";
my $wire = "$root/submissions";
my $respond = "$root/respond";
my $source = '';
my $draft = '';
my $tail = '';
my $packet = '';
my $pasting = 0;
my $turn = 0;

sub read_frame {
    open(my $input, '<:raw', $frame) or die "open frame: $!";
    local $/;
    return <$input>;
}

sub draw {
    my $screen = $source;
    if (length($draft)) {
        my $printed = $draft;
        $printed =~ s/\r\n?|\n/\n/g;
        $screen =~ s/^❯.*$/❯ $printed/m;
    }
    $screen =~ s/\n/\r\n/g;
    print "\e[H\e[2Jlogin-fixture-ready\r\n", $tail, $screen;
    open(my $seen, '>', "$marker.tmp") or die "open drawn: $!";
    print $seen "login-fixture-ready";
    close($seen) or die "close drawn: $!";
    rename("$marker.tmp", $marker) or die "rename drawn: $!";
    open(my $bytes, q(>:raw), "$root/drawn-frame.tmp") or die "open drawn bytes: $!";
    print $bytes $source;
    close($bytes) or die "close drawn bytes: $!";
    rename("$root/drawn-frame.tmp", "$root/drawn-frame") or die "rename drawn bytes: $!";
}

system('stty raw -echo') == 0 or die 'stty raw';
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h\e]2;login-fixture-ready\a";
$source = read_frame();
draw();
while (!-e $exit) {
    my $new_source = read_frame();
    if ($new_source ne $source) {
        $source = $new_source;
        draw();
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.01) > 0;
    last unless sysread(STDIN, my $chunk, 4096);
    $packet .= $chunk;
    while (length($packet)) {
        if ($packet =~ s/^\e\[200~//) { $pasting = 1; next; }
        if ($packet =~ s/^\e\[201~//) { $pasting = 0; next; }
        last if index("\e[200~", $packet) == 0 || index("\e[201~", $packet) == 0;
        my $byte = substr($packet, 0, 1, '');
        if (!$pasting && $byte eq "\r") {
            if (length($draft)) {
                open(my $log, '>>:raw', $wire) or die "open submissions: $!";
                my $kind = index($draft, 'login-calibration') >= 0 ? 'calibration' : 'automatic';
                print $log "$kind\n";
                close($log) or die "close submissions: $!";
                $turn++;
                $tail = "Synthetic turn $turn\r\n";
                if (-e $respond) {
                    open(my $answer, '<:raw', $respond) or die "open answer: $!";
                    local $/;
                    $source = <$answer>;
                    open(my $save, '>:raw', "$frame.tmp") or die "open next frame: $!";
                    print $save $source;
                    close($save) or die "close next frame: $!";
                    rename("$frame.tmp", $frame) or die "publish answer: $!";
                }
            }
            $draft = '';
        } elsif (!$pasting && $byte eq "\x15") {
            $draft = '';
        } else {
            $draft .= $byte;
        }
    }
    draw();
}
print "\e[?2004l";
system('stty sane');
