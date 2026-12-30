//! A stand-in for a STARTING Codex 0.180.0 that replays its measured frames
//! (`tests/fixtures/codex-start/`, `tests/fixtures/codex-trust/`) and answers
//! keys as the real one was measured to.
//!
//! It draws the starting frame, then at one moment its trust question or the
//! ready frame. A paste on the question is lost and an Enter there accepts it.
//! A turn entered while starting is held and sent by the fake itself once it is
//! ready. It draws a pasted text late, as measured. Every input is written to
//! `codex.log` with the frame it met, and an Enter also with whether the box
//! already showed the text (`draft`) or not yet (`unseen`).

#![allow(
    clippy::expect_used,
    reason = "fixture setup failures name the missing fact"
)]
#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and read real files; the boundary is about what PRODUCT code may reach"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const START_80: &str = include_str!("../fixtures/codex-start/codex-start-0.180.0-80x24.esc");
const START_200: &str = include_str!("../fixtures/codex-start/codex-start-0.180.0-200x50.esc");
const START_39: &str = include_str!("../fixtures/codex-start/codex-start-0.180.0-39x23.esc");
const READY_80: &str = include_str!("../fixtures/codex-start/codex-ready-0.180.0-80x24.esc");
const READY_200: &str = include_str!("../fixtures/codex-start/codex-ready-0.180.0-200x50.esc");
const READY_39: &str = include_str!("../fixtures/codex-start/codex-ready-0.180.0-39x23.esc");
const READY_DEFAULT_80: &str =
    include_str!("../fixtures/codex-start/codex-ready-default-0.180.0-80x24.esc");
const READY_NOVA_200: &str =
    include_str!("../fixtures/codex-start/codex-ready-nova-0.180.0-200x50.esc");
const READY_NOVA_39: &str =
    include_str!("../fixtures/codex-start/codex-ready-nova-0.180.0-39x23.esc");
const READY_PROBE_80: &str =
    include_str!("../fixtures/codex-start/codex-ready-probe-0.180.0-80x24.esc");
const READY_FOLDER_80: &str =
    include_str!("../fixtures/codex-start/codex-ready-folder-0.180.0-80x24.esc");
const READY_PLAIN_200: &str =
    include_str!("../fixtures/codex-start/codex-ready-plain-0.180.0-200x50.esc");
const DRAFT_PLAIN_200: &str =
    include_str!("../fixtures/codex-start/codex-draft-plain-0.180.0-200x50.esc");
const START_SHADED_200: &str =
    include_str!("../fixtures/codex-start/codex-start-shaded-0.180.0-200x50.esc");
const START_SHADED_39: &str =
    include_str!("../fixtures/codex-start/codex-start-shaded-0.180.0-39x23.esc");
const READY_SHADED_200: &str =
    include_str!("../fixtures/codex-start/codex-ready-shaded-0.180.0-200x50.esc");
const READY_SHADED_NOVA_39: &str =
    include_str!("../fixtures/codex-start/codex-ready-shaded-nova-0.180.0-39x23.esc");
const READY_SHADED_FOLDER_200: &str =
    include_str!("../fixtures/codex-start/codex-ready-shaded-folder-0.180.0-200x50.esc");
const READY_SHADED_PLAIN_200: &str =
    include_str!("../fixtures/codex-start/codex-ready-shaded-plain-0.180.0-200x50.esc");
const DRAFT_SHADED_PLAIN_200: &str =
    include_str!("../fixtures/codex-start/codex-draft-shaded-plain-0.180.0-200x50.esc");
const QUESTION_200: &str =
    include_str!("../fixtures/codex-trust/codex-trust-modal-0.180.0-200x50.esc");

/// The measured frames of one pane size.
#[derive(Clone, Copy)]
pub struct Frames {
    pub columns: u16,
    pub rows: u16,
    start: &'static str,
    ready: &'static str,
    /// The ready frame with a text in its box, where the row under the box is not the same then.
    filled: &'static str,
}

pub const AT_80: Frames = Frames {
    columns: 80,
    rows: 24,
    start: START_80,
    ready: READY_80,
    filled: "",
};
pub const AT_80_DEFAULT: Frames = Frames {
    ready: READY_DEFAULT_80,
    ..AT_80
};
pub const AT_200: Frames = Frames {
    columns: 200,
    rows: 50,
    start: START_200,
    ready: READY_200,
    filled: "",
};
pub const AT_39: Frames = Frames {
    columns: 39,
    rows: 23,
    start: START_39,
    ready: READY_39,
    filled: "",
};
/// Two model names that ae does not know.
pub const AT_200_NOVA: Frames = Frames {
    ready: READY_NOVA_200,
    ..AT_200
};
pub const AT_39_NOVA: Frames = Frames {
    ready: READY_NOVA_39,
    ..AT_39
};
pub const AT_80_PROBE: Frames = Frames {
    ready: READY_PROBE_80,
    ..AT_80
};
/// The status line is a setting of the user: here it names the folder alone, or nothing.
pub const AT_80_FOLDER: Frames = Frames {
    ready: READY_FOLDER_80,
    ..AT_80
};
pub const AT_200_PLAIN: Frames = Frames {
    ready: READY_PLAIN_200,
    filled: DRAFT_PLAIN_200,
    ..AT_200
};
/// The same once somebody looks at the session: codex knows the colours of the terminal then, and
/// draws the box without rules and with a blank row under it.
pub const AT_200_SHADED: Frames = Frames {
    start: START_SHADED_200,
    ready: READY_SHADED_200,
    ..AT_200
};
pub const AT_39_SHADED_NOVA: Frames = Frames {
    start: START_SHADED_39,
    ready: READY_SHADED_NOVA_39,
    ..AT_39
};
pub const AT_200_SHADED_FOLDER: Frames = Frames {
    ready: READY_SHADED_FOLDER_200,
    ..AT_200_SHADED
};
pub const AT_200_SHADED_PLAIN: Frames = Frames {
    ready: READY_SHADED_PLAIN_200,
    filled: DRAFT_SHADED_PLAIN_200,
    ..AT_200_SHADED
};

/// When the trust question comes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// Never: codex knows the folder.
    Never,
    /// Instead of the ready frame.
    AfterStart,
    /// On the ready frame, when the test publishes `codex.ask`.
    OnAsk,
    /// On the ready frame, right after the paste was taken.
    AfterPaste,
}

/// What a person at the pane types into the box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Person {
    Absent,
    /// While codex starts: the footer comes under a box that is not empty.
    WhileStarting,
    /// Behind the pasted text.
    BehindThePaste,
    /// Behind the pasted text, at the moment the question is answered.
    AtTheAnswer,
}

/// How one start behaves.
#[derive(Clone, Copy)]
pub struct Plan<'a> {
    pub frames: Frames,
    /// How long the starting frame stands, at first and after an answer.
    pub starting: Duration,
    pub question: Question,
    /// The folder the question names.
    pub folder: &'a str,
    /// Never draws the model footer, and takes a turn all the same.
    pub footerless: bool,
    /// How long a pasted text is not drawn: measured up to 1.6 s.
    pub late: Duration,
    pub person: Person,
}

impl Plan<'_> {
    pub const KNOWN: Self = Self {
        frames: AT_200,
        starting: Duration::from_millis(1500),
        question: Question::Never,
        folder: "",
        footerless: false,
        late: Duration::from_millis(1600),
        person: Person::Absent,
    };
}

const SCRIPT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(time);
my $dir = '__DIR__';
my $columns = __COLUMNS__;
my $starting = __STARTING__;
my $question = '__QUESTION__';
my $footerless = __FOOTERLESS__;
my $late = __LATE__;
my $person = '__PERSON__';
sub slurp { open(my $fh, '<:raw', "$dir/$_[0]") or die "$_[0]: $!"; local $/; my $all = <$fh>; return $all // ''; }
sub publish {
    open(my $fh, '>:raw', "$dir/$_[0].tmp") or die; print $fh $_[1]; close($fh) or die;
    rename("$dir/$_[0].tmp", "$dir/$_[0]") or die;
}
my $born = time;
sub note {
    open(my $fh, '>>:raw', "$dir/codex.log") or die;
    printf $fh "%d %s\n", time * 1000, $_[0]; close($fh) or die;
}
my %frame = map { $_ => slurp("codex.$_") } qw(start ready question filled);
my $words = 'my own words';
my $typed = '';
my $placeholder = "\e[2mAsk Codex to do anything\e[0m";
my ($state, $draft, $held, $asked, $turns) = ('start', undef, 0, 0, 0);
__PRIVATE_STATE__
my $since = time;
# When the box shows the paste that it has already taken; 0 once it does.
my $drawn_at = 0;
sub scalars { my $n = () = $_[0] =~ /[^\x80-\xBF]/g; return $n; }
# A long paste is one chip, a short one its text wrapped at the box's edge.
sub box {
    return '[Pasted Content ' . scalars($draft) . ' chars]' . $typed if scalars($draft) > 1000;
    # A shared executable can serve two panes, or see a split after exec.
    # Explicit plans keep the measured width. Only shared drafts ask the tty.
    my $width = $columns // (split ' ', `stty size`)[1];
    die 'no room for the draft' unless defined $width && $width > 3;
    my @rows;
    for my $line (split /\n/, $draft . $typed, -1) {
        my $row = '';
        # codex also breaks after a slash, a hyphen and an em dash.
        while ($line =~ m{( *)([^ ]*?(?:[-/]|\xe2\x80\x94)|[^ ]+)}g) {
            my ($blank, $piece) = ($1, $2);
            if ($row ne '' && scalars($row . $blank . $piece) > $width - 3) { push @rows, $row; $row = $piece; }
            else { $row .= $blank . $piece; }
        }
        push @rows, $row;
    }
    return join("\n  ", @rows);
}
sub draw {
    my $body = $frame{$state};
    if ($state ne 'question' && defined $draft && !$drawn_at) {
        my ($head, $tail) = split /\Q$placeholder\E/, $body, 2;
        my $shown = box();
        if ($state eq 'start') {
            my $under = $held ? "  \e[1mWaiting for startup\e[0m  \xc2\xb7 \e[1mesc\e[0m cancel" : '';
            my $style = qr/(?:\e\[[\d;]*m)+/;
            $tail =~ s/  $style\?$style for shortcuts/$under/ or die 'the starting hint row';
        } else {
            # A draft hides the row under the footer. Where no footer stands, a part of it stays.
            $tail =~ s/\n[^\n]*for agents[^\n]*/$frame{filled}/;
        }
        $body = $head . $shown . $tail;
    }
    $body =~ s/\s+\z//;
    $body =~ s/\n/\r\n/g;
    print "\e[H\e[2J$body";
    publish('codex.state', $state);
}
sub enter_state { ($state, $since) = ($_[0], time); draw(); }
sub turn {
    ++$turns; note("turn $_[0]"); publish('codex.turn', $draft . $typed);
    ($draft, $held, $typed, $drawn_at) = (undef, 0, '', 0);
}
sub settled {
    return if $state ne 'start' || time - $since < $starting;
    if ($question eq 'start' && !$asked) { $asked = 1; enter_state('question'); return; }
    return if $footerless;
    turn('held') if $held;
    enter_state('ready');
}
system('stty raw -echo 2>/dev/null');
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
draw();
my $input = '';
while (1) {
    if (-e "$dir/__EXIT__") { system('stty sane 2>/dev/null'); exit 0; }
    if ($person eq 'starting' && time - $born >= $starting / 2) { $person = ''; $draft = $words; draw(); }
    if ($drawn_at && time >= $drawn_at) { $drawn_at = 0; draw() if $state ne 'question'; }
    settled();
    if ($question eq 'ask' && !$asked && -e "$dir/codex.ask") { $asked = 1; enter_state('question'); }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.02) > 0) {
        sysread(STDIN, my $chunk, 65536) or exit 0;
        $input .= $chunk;
    }
    while ($input ne '') {
        if ($input =~ /\A\e\[200~/) {
            last unless $input =~ s/\A\e\[200~(.*?)\e\[201~//s;
            my $text = $1;
            $text =~ s/\r/\n/g;
            note("paste $state");
            next if $state eq 'question';
            $draft = ($draft // '') . $text;
            $drawn_at = time + $late;
            $typed = " and $words" if $person eq 'behind';
            if ($question eq 'paste' && !$asked) { $asked = 1; enter_state('question'); }
        } elsif (length($input) < 6 && index("\e[200~", $input) == 0) {
            last;
        } elsif ($input =~ s/\A\r//) {
            if ($state eq 'question') {
                note('enter question');
                note('trusted');
                $typed = " and $words" if $person eq 'answer' && defined $draft;
                enter_state('start');
                next;
            }
            note("enter $state" . (!defined $draft ? '' : $drawn_at ? ' unseen' : ' draft'));
            if (!defined $draft) { next; }
            elsif ($state eq 'ready' || $footerless) { turn('sent'); draw(); }
            else { $held = 1; draw(); }
        } else {
            $input =~ s/\A(.)//s;
            note(sprintf('key %s %02x', $state, ord($1)));
        }
    }
}
"#;

/// Write the fake as the executable `file`, with its files in `dir`.
pub fn install(file: &Path, dir: &Path, plan: Plan<'_>) {
    let script = script(dir, plan, "");
    std::fs::write(file, script).unwrap_or_else(|why| panic!("the fake codex: {why}"));
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("an executable fake: {why}"));
}

/// Shared launches need only a ready box. Panes and resumes share the
/// read-only captures, but each process owns its log, state and turn files.
pub fn ready(scratch: &Path) -> String {
    let dir = scratch.join("codex-frames");
    std::fs::create_dir(&dir).expect("a directory for the measured screens");
    let plan = Plan {
        frames: AT_39,
        starting: Duration::ZERO,
        late: Duration::ZERO,
        ..Plan::KNOWN
    };
    script(
        &dir,
        plan,
        r#"$dir .= "/pane-$$"; mkdir($dir) or die $!;
$state = 'ready';
$columns = undef;"#,
    )
}

fn script(dir: &Path, plan: Plan<'_>, private_state: &str) -> String {
    let question = QUESTION_200.replace("/tmp/codex-trust-probe", plan.folder);
    let filled = plan.frames.filled.lines().last();
    let filled = filled.map_or_else(String::new, |row| format!("\n{row}"));
    for (name, text) in [
        ("codex.start", plan.frames.start),
        ("codex.ready", plan.frames.ready),
        ("codex.question", question.as_str()),
        ("codex.filled", filled.as_str()),
        ("codex.log", ""),
    ] {
        std::fs::write(dir.join(name), text).unwrap_or_else(|why| panic!("{name}: {why}"));
    }
    SCRIPT
        .replace("__PRIVATE_STATE__", private_state)
        .replace("__DIR__", &dir.display().to_string())
        .replace("__COLUMNS__", &plan.frames.columns.to_string())
        .replace("__STARTING__", &plan.starting.as_secs_f64().to_string())
        .replace(
            "__QUESTION__",
            match plan.question {
                Question::Never => "never",
                Question::AfterStart => "start",
                Question::OnAsk => "ask",
                Question::AfterPaste => "paste",
            },
        )
        .replace("__FOOTERLESS__", if plan.footerless { "1" } else { "0" })
        .replace("__LATE__", &plan.late.as_secs_f64().to_string())
        .replace(
            "__PERSON__",
            match plan.person {
                Person::Absent => "",
                Person::WhileStarting => "starting",
                Person::BehindThePaste => "behind",
                Person::AtTheAnswer => "answer",
            },
        )
}

/// One input the fake took: when, in milliseconds since the epoch, and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub at: u64,
    pub what: String,
}

/// Everything the fake in `dir` took, in order.
pub fn inputs(dir: &Path) -> Vec<Input> {
    std::fs::read_to_string(dir.join("codex.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let (at, what) = line.split_once(' ').expect("a log row");
            Input {
                at: at.parse().expect("milliseconds"),
                what: what.to_owned(),
            }
        })
        .collect()
}

/// The words of [`inputs`] alone.
pub fn taken(dir: &Path) -> Vec<String> {
    inputs(dir).into_iter().map(|input| input.what).collect()
}

/// Wait until the fake has taken a turn, and answer the turn's text.
pub fn turn(dir: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(dir.join("codex.turn")) {
            return text;
        }
        assert!(Instant::now() < deadline, "no turn: {:?}", taken(dir));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A `tmux` that forwards every call, and lets the trust question come between
/// the launch turn's buffer load and its paste: it answers the load only once
/// the question is drawn. The answer is the directory to put first on `PATH`.
pub fn ask_before_paste(dir: &Path) -> PathBuf {
    ask_after(
        dir,
        "(grep { $_ eq 'load-buffer' } @ARGV) && (grep { index($_, 'ae-launch-') == 0 } @ARGV)",
    )
}

/// [`ask_before_paste`], with the question behind the call that selects a
/// pane under a ready box: a launch makes it when only its last look for
/// questions is left.
pub fn ask_before_the_last_look(dir: &Path) -> PathBuf {
    ask_after(
        dir,
        r"(grep { $_ eq 'select-pane' } @ARGV) && $ARGV[-2] eq '-t' && drawn() =~ /\Aready/",
    )
}

/// [`ask_before_paste`], with the question behind the `looks`th read of the
/// screen on which the fake still starts. Such a test needs no clock.
pub fn ask_after_looks(dir: &Path, looks: usize) -> PathBuf {
    let read = r"(grep { $_ eq 'capture-pane' } @ARGV) && drawn() =~ /\Astart/";
    ask_after(dir, &format!("{read} && looks() >= {looks}"))
}

/// The wrapper of these: the question comes right after the first call that
/// `moment`, a Perl condition, holds for.
fn ask_after(dir: &Path, moment: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&path)
        .map(|entry| entry.join("tmux"))
        .find(|file| file.is_file())
        .expect("the real tmux");
    let bin = dir.join("ask-before-paste");
    std::fs::create_dir(&bin).expect("a wrapper directory");
    let wrapper = bin.join("tmux");
    let script = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($real, $dir) = ('__REAL__', '__DIR__');
sub drawn { open(my $fh, '<', "$dir/codex.state") or return ''; return <$fh> // ''; }
sub looks {
    open(my $fh, '>>', "$dir/codex.looks") or die "looks: $!";
    print $fh '.';
    close($fh) or die "looks: $!";
    return -s "$dir/codex.looks";
}
if (!-e "$dir/codex.ask" && __MOMENT__) {
    system { $real } $real, @ARGV;
    die "tmux: $?" if $?;
    open(my $ask, '>', "$dir/codex.ask") or die "ask: $!";
    close($ask);
    for (1 .. 1000) {
        exit 0 if drawn() =~ /\Aquestion/;
        select(undef, undef, undef, 0.02);
    }
    die 'the question was never drawn';
}
exec { $real } $real, @ARGV;
die "tmux: $!";
"#
    .replace("__MOMENT__", moment)
    .replace("__REAL__", &real.display().to_string())
    .replace("__DIR__", &dir.display().to_string());
    std::fs::write(&wrapper, script).expect("the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .expect("an executable wrapper");
    crate::warm::script(&wrapper);
    bin
}
