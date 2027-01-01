//! Frozen acceptance of the turn after a connection error: a seat whose last turn
//! ended on a known network or API error goes on by itself, and after the bound a
//! person hears of it.
//!
//! The first half reads the measured screens with the public reader. The second half
//! runs the public watchdog cycle by cycle on a private tmux server. Its seats are a
//! fake tool that draws the measured rows around its own input box, takes a turn as
//! the real tools do and ends it as the test says. The fake supplies no verdict.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state, shell and tmux effects"
)]

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, Runner, ae};
use super::peerrestart_spec::{ROLE, executable, install_claude, private, role_dir, row, started};
use super::relay_chat_spec::wait_for;
use super::watchdog_step::Stepper;
use ae::autoreseat::{ATTEMPT_ACTION, FAILED_ACTION, RETURN_ACTION, return_episode};
use ae::events::Event;
use ae::time::Timestamp;
use ae::watchdog::{API_RETRY_ACTION, API_RETRY_TEXT, api_failure};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const NOTICE: &str = "api-stall-notice";
/// Claude Code 2.1.330 after its connection dropped, as captured.
const DROPPED: &str =
    include_str!("../fixtures/claude-composer/claude-resend-try-again-2.1.330.esc");
/// The same screen before that, when its last turn ended on another error.
const LOGIN: &str =
    include_str!("../fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc");
const TOO_LARGE: &str = include_str!("../fixtures/claude-composer/claude-rewind-hint-2.1.330.esc");
/// The error row of [`DROPPED`].
const LOST: &str = "API Error: Connection to the API was lost (ECONNRESET). This is usually temporary — try again.";
/// Codex 0.174.0 without a turn, as captured.
const CODEX_IDLE: &str = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
const CODEX_ERROR: &str =
    "exceeded retry limit, last status: 429 Too Many Requests, request id: req_synthetic";

// ---- the reader ----

/// `text` without its colors and links: what a plain capture holds.
fn plain(text: &str) -> String {
    let (mut drawn, mut chars) = (String::new(), text.chars());
    while let Some(next) = chars.next() {
        if next != '\u{1b}' {
            drawn.push(next);
            continue;
        }
        let is_link = chars.next() == Some(']');
        for inner in chars.by_ref() {
            if (is_link && inner == '\\') || (!is_link && inner.is_ascii_alphabetic()) {
                break;
            }
        }
    }
    drawn
}

/// [`DROPPED`] with `rows` right below its error.
fn below(rows: &str) -> String {
    let frame = plain(DROPPED);
    assert_eq!(frame.matches(LOST).count(), 1, "SETUP: one error row");
    frame.replace(LOST, &format!("{LOST}\n\n{rows}"))
}

/// [`DROPPED`] whose last message was `echo`.
fn after(echo: &str) -> String {
    let frame = plain(DROPPED);
    assert_eq!(frame.matches("❯ fifth message").count(), 1, "SETUP");
    frame.replace("❯ fifth message", &format!("❯ {echo}"))
}

/// [`CODEX_IDLE`] with `rows` above its box.
fn codex(rows: &str) -> String {
    let frame = plain(CODEX_IDLE);
    let at = frame.find("────").expect("SETUP: the rule over the box");
    format!("› a synthetic message\n\n{rows}\n\n{}", &frame[at..])
}

#[test]
fn the_measured_connection_error_at_the_end_of_the_turn_is_read() {
    let (row, ours) = api_failure(&plain(DROPPED), "claude").expect("the last turn failed");
    assert!(
        row.starts_with("API Error: Connection to the API was lost (ECONNRESET)"),
        "{row}"
    );
    assert!(!ours, "a person wrote the last message");
    let bare = plain(DROPPED).replace("Resend your message to try again", "");
    assert!(
        api_failure(&bare, "claude").is_some(),
        "with an empty box too"
    );
    assert_eq!(
        api_failure(&plain(DROPPED), "codex"),
        None,
        "another tool's row"
    );
}

#[test]
fn every_known_error_of_the_two_tools_is_read() {
    for head in [
        "API Error: Server is temporarily limiting requests",
        "API Error: Request rejected (429)",
        "API Error: Repeated 529 Overloaded errors",
        "API Error: 503 Service Unavailable",
        "API Error: Overloaded",
        "API Error: Can not reach the API server",
    ] {
        // The tool wraps a long row and indents what follows.
        for mark in ["⏺", "●"] {
            let cell = format!("{head} · this may be\n  a temporary issue. Try again.");
            let frame = plain(DROPPED)
                .replace(LOST, &cell)
                .replace("⏺ API Error", &format!("{mark} API Error"));
            let read = api_failure(&frame, "claude");
            assert!(
                read.is_some_and(|(row, _)| row.starts_with(head)),
                "{mark} {head}"
            );
        }
    }
    for head in [
        "rate limit exceeded",
        "exceeded retry limit, last status: 429 Too Many Requests",
        "exceeded retry limit, last status: 503 Service Unavailable",
        "unexpected status 429 Too Many Requests",
        "unexpected status 503 Service Unavailable",
        "Selected model is at capacity",
        "Rate limit exceeded",
        "RateLimitError",
        "ratelimit_exceeded",
    ] {
        let read = api_failure(&codex(&format!("■ {head}: try again later")), "codex");
        assert!(read.is_some_and(|(row, _)| row.starts_with(head)), "{head}");
    }
}

#[test]
fn an_error_that_a_later_row_follows_is_over() {
    for (why, rows) in [
        ("an answer", "⏺ I read the file."),
        ("a tool", "⏺ Bash(ls)\n  ⎿  a.txt"),
        ("a message", "❯ go on, please"),
        (
            "a finished turn",
            "❯ go on\n\n⏺ Done.\n\n✻ Brewed for 3s · done 4:48 PM",
        ),
        (
            "an interrupted turn",
            "❯ go on\n  ⎿  Interrupted · What should Claude do instead?",
        ),
        (
            "an unknown error",
            "❯ go on\n\n⏺ API Error: 529 probe overloaded_error. Try again.",
        ),
    ] {
        assert_eq!(api_failure(&below(rows), "claude"), None, "{why}");
    }
    for (why, rows) in [
        (
            "an answer",
            "■ rate limit exceeded: x\n\n• I read the file.",
        ),
        ("a message", "■ rate limit exceeded: x\n\n› go on, please"),
        (
            "an interruption",
            "■ rate limit exceeded: x\n\n■ Conversation interrupted - use /feedback",
        ),
    ] {
        assert_eq!(api_failure(&codex(rows), "codex"), None, "{why}");
    }
}

#[test]
fn an_error_that_a_resend_does_not_cure_is_none() {
    for (why, frame) in [
        ("a login", plain(LOGIN)),
        ("a request that is too large", plain(TOO_LARGE)),
        (
            "an unknown row",
            plain(DROPPED).replace(LOST, "API Error: 500 probe api_error"),
        ),
        (
            "a quoted row",
            plain(DROPPED).replace(&format!("⏺ {LOST}"), &format!("  ⏺ {LOST}")),
        ),
        (
            "a usage limit",
            after("go on\n  ⎿  You've hit your session limit · resets 3pm"),
        ),
        ("a turn that runs", {
            let mode = "auto mode on (shift+tab to cycle)";
            below("✢ Computing… (1s · ↓ 3 tokens)")
                .replace(mode, &format!("{mode} · esc to interrupt"))
        }),
    ] {
        assert_eq!(api_failure(&frame, "claude"), None, "{why}: {frame}");
    }
    let working = codex("■ rate limit exceeded: x\n\n• Working (11s • esc to interrupt)");
    assert_eq!(api_failure(&working, "codex"), None, "a turn that runs");
    let limit = codex("■ You’ve hit your usage limit.\n\n■ rate limit exceeded: x");
    assert_eq!(api_failure(&limit, "codex"), None, "a usage limit");
}

/// A draft can hold the turn back. The error is still the end of the last turn.
#[test]
fn a_draft_in_the_box_does_not_hide_the_error() {
    let frame = plain(DROPPED).replace("Resend your message to try again", "and then the tests");
    assert!(api_failure(&frame, "claude").is_some());
    let frame = codex("■ rate limit exceeded: x").replace("Ask Codex to do anything", "and then");
    assert!(api_failure(&frame, "codex").is_some());
}

/// Claude Code 2.1.354 writes the title of the session into the upper rule of its box,
/// and at a long conversation a hint above that rule or below the last row.
#[test]
fn a_title_or_the_clear_hint_at_the_box_does_not_hide_the_error() {
    let frame = plain(DROPPED);
    let rule = "─".repeat(120);
    assert_eq!(frame.matches(&rule).count(), 2, "SETUP: the box: {frame}");
    let title = " Probe title words (Branch 2) ─";
    let titled = format!("{}{title}", "─".repeat(120 - title.chars().count()));
    let hint = format!("{:>118}", "new task? /clear to save 173.4k tokens");
    let above = frame.replacen(&rule, &format!("{hint}\n{rule}"), 1);
    let below = format!("{}\n{hint}\n", frame.trim_end());
    for (why, frame) in [
        ("a title", frame.replacen(&rule, &titled, 1)),
        ("the hint above the box", above.clone()),
        ("the hint below the box", below),
        ("both", above.replacen(&rule, &titled, 1)),
    ] {
        let read = api_failure(&frame, "claude");
        assert!(
            read.is_some_and(|(row, _)| row.starts_with("API Error: Connection")),
            "{why}: {frame}"
        );
        let over = frame.replace(LOST, &format!("{LOST}\n\n⏺ I read the file."));
        assert_eq!(api_failure(&over, "claude"), None, "{why}, an answer");
    }
}

/// The words of `text` in rows of at most `width`, further rows indented as an echo is.
fn wrapped(text: &str, width: usize) -> String {
    let mut rows = vec![String::new()];
    for word in text.split(' ') {
        let row = rows.last_mut().expect("a row");
        if row.is_empty() {
            row.push_str(word);
        } else if row.chars().count() + 1 + word.chars().count() > width {
            rows.push(word.to_owned());
        } else {
            row.push(' ');
            row.push_str(word);
        }
    }
    rows.join("\n  ")
}

#[test]
fn only_our_own_last_turn_above_the_error_is_a_proof() {
    let ours = |frame: &str, tool: &str| api_failure(frame, tool).expect("the error is read").1;
    let turn = format!("{API_RETRY_TEXT} [0123456789ab]");
    let sent = format!("⟦ae:msg from watchdog⟧\n  {}", wrapped(&turn, 70));
    assert!(ours(&after(&wrapped(&turn, 70)), "claude"), "the bare turn");
    assert!(ours(&after(&sent), "claude"), "with its first line");
    let in_codex = |text: &str| {
        format!("■ rate limit exceeded: old\n\n› {text}\n\n■ rate limit exceeded: new")
    };
    assert!(ours(&codex(&in_codex(&sent)), "codex"), "in the other tool");

    for (why, echo) in [
        ("no number of the try", API_RETRY_TEXT.to_owned()),
        (
            "a number that is too short",
            format!("{API_RETRY_TEXT} [0123456789a]"),
        ),
        (
            "not the form of the number",
            format!("{API_RETRY_TEXT} [0123456789AB]"),
        ),
        (
            "a person who quotes it",
            format!("Why do I read \"{turn}\"?"),
        ),
        ("words behind it", format!("{turn} and one more thing")),
        ("a newer message", format!("{turn}\n\n⏺ {LOST}\n\n❯ go on")),
    ] {
        assert!(!ours(&after(&echo), "claude"), "{why}");
    }
}

/// Our turn did a part of the work before the next error ended it.
#[test]
fn work_between_our_turn_and_the_new_error_keeps_the_proof() {
    let turn = format!("⟦ae:msg from watchdog⟧ {API_RETRY_TEXT} [0123456789ab]");
    let output = |rows: usize| {
        let rows: Vec<String> = (1..=rows).map(|at| format!("     file-{at}.txt")).collect();
        rows.join("\n")
    };
    for rows in [1, 25] {
        let work = format!("Bash(ls)\n  ⎿  file-0.txt\n{}", output(rows));
        let frame = after(&format!("{}\n\n⏺ {work}", wrapped(&turn, 100)));
        let read = api_failure(&frame, "claude");
        assert!(read.is_some_and(|(_, ours)| ours), "{rows} rows: {frame}");
        let said = format!("⏺ I read the plan first.\n\n⏺ {work}\n\n⏺ One file is left.");
        let frame = after(&format!("{}\n\n{said}", wrapped(&turn, 100)));
        let read = api_failure(&frame, "claude");
        assert!(read.is_some_and(|(_, ours)| ours), "with words: {frame}");
        let frame = codex(&format!(
            "› {}\n\n• Ran ls\n  └ file-0.txt\n{}\n\n■ rate limit exceeded: new",
            wrapped(&turn, 70),
            output(rows)
        ));
        let read = api_failure(&frame, "codex");
        assert!(read.is_some_and(|(_, ours)| ours), "in codex: {frame}");
    }
}

#[test]
fn the_turn_says_what_happened_and_what_to_check_first() {
    assert_eq!(API_RETRY_TEXT.lines().count(), 1, "one line");
    assert!(
        API_RETRY_TEXT.chars().count() <= 400,
        "short: {API_RETRY_TEXT}"
    );
    let text = API_RETRY_TEXT.to_lowercase();
    let at = |word: &str| text.find(word).unwrap_or_else(|| panic!("{word}: {text}"));
    assert!(at("connection") < at("check"), "first the cause: {text}");
    assert!(
        at("check") < at("already"),
        "then what is already done: {text}"
    );
    assert!(text.contains("outside"), "outside effects too: {text}");
    let then = &text[at("already")..];
    let goes_on = ["go on", "continue"].iter().any(|word| then.contains(word));
    assert!(goes_on, "and at last to go on: {text}");
}

// ---- the seats ----

/// A copy of perl with the tool's name runs this. It draws the transcript `above`, its
/// input box and its footer, and draws them again when the file `update` comes. A paste
/// stays in the box until a key sends it. The turn then ends with the file `answer`.
/// `joins` holds what a person types right behind a paste, `draft` what stands in the
/// box, `hint` the tool's own words in an empty box, and `busy` says that a turn runs.
/// `bottom` stands in place of the box and the footer, and `tag` in the echo of a turn in
/// place of the number that was sent. `title` gives the box of Claude a title and the hint
/// of a long conversation. `wire` keeps every byte. `quit` ends the tool.
const TOOL: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep);
my ($dir, $kind) = ('__DIR__', '__KIND__');
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
sub slurp {
    open(my $file, '<:raw', "$dir/$_[0]") or return '';
    local $/;
    return <$file> // '';
}
sub add {
    open(my $file, '>>:raw', "$dir/$_[0]") or die $!;
    print $file $_[1];
    close($file) or die $!;
}
my ($above, $box, $hint, $busy, $wire, $pasting) = ('', '', '', 0, '', 0);
my ($dot, $nbsp) = ("\xc2\xb7", "\xc2\xa0");
sub draw {
    (my $text = $box) =~ s/\n/\r\n  /g;
    my @rows = split(/\n/, $above, -1);
    splice(@rows, 0, @rows - 30) if @rows > 30;
    my (undef, $wide) = split(/\s+/, `stty size`);
    my $rule = "\xe2\x94\x80" x $wide;
    if (-e "$dir/bottom") {
        push @rows, '', split(/\n/, slurp('bottom'));
    } elsif ($kind eq 'claude') {
        push @rows, '', "\xe2\x9c\xa2 Computing\xe2\x80\xa6 (3s $dot \xe2\x86\x93 3 tokens)" if $busy;
        my $shown = $text ne '' ? "$text\e[7m \e[0m"
            : $hint ne '' ? "\e[7m" . substr($hint, 0, 1) . "\e[0;2m" . substr($hint, 1) . "\e[0m"
            : "\e[7m \e[0m";
        my $stop = $busy ? " $dot esc to interrupt" : '';
        my $top = $rule;
        if (-e "$dir/title") {
            $top = "\xe2\x94\x80" x ($wide - 31) . " Probe title words (Branch 2) \xe2\x94\x80";
            push @rows, '', sprintf('%*s', $wide - 2, 'new task? /clear to save 173.4k tokens');
        } else {
            push @rows, '';
        }
        push @rows, "\e[38;5;244m$top", "\e[39m\xe2\x9d\xaf$nbsp$shown", "\e[38;5;244m$rule",
            "\e[39m  \e[38;5;220m\xe2\x8f\xb5\xe2\x8f\xb5 auto mode on\e[38;5;246m (shift+tab to cycle)$stop\e[39m";
    } else {
        my $grey = "\e[38;2;128;128;128m$rule";
        push @rows, '', "\e[1m\xe2\x80\xa2\e[0m \e[2mWorking\e[0m \e[2m(11s \xe2\x80\xa2 \e[0;1mesc\e[0;2m to interrupt)\e[0m" if $busy;
        my $shown = $text ne '' ? $text : "\e[2mAsk Codex to do anything\e[0m";
        push @rows, '', $grey, "\e[1m\e[39m\xe2\x80\xba\e[0m $shown", $grey,
            "\e[39m  \e[38;2;246;226;183mGPT-6.2-Sol high\e[39m $dot \e[38;2;171;223;167m~/projects/workspace/ae\e[39m $dot \e[38;2;143;179;239mmain\e[39m";
        push @rows, "  \e[1m\xe2\x86\x90\e[0m for agents $dot \e[1m?\e[0m for shortcuts" if $text eq '';
    }
    print "\e[0m\e[H\e[2J" . join("\r\n", @rows);
}
sub update {
    ($above, $box, $hint, $busy) = (slurp('above'), slurp('draft'), slurp('hint'), -e "$dir/busy");
    draw();
    unlink("$dir/update");
}
# A test can move the client's files at a submit, as a real client does at a new turn: a line is
# `row` or `file`, a path and a text, with tabs. A row is appended, a file is rewritten.
sub moves {
    for my $line (split(/\n/, slurp('at_submit'))) {
        my ($how, $path, $text) = split(/\t/, $line, 3);
        open(my $file, $how eq 'row' ? '>>:raw' : '>:raw', $path) or die $!;
        print $file $how eq 'row' ? "$text\n" : $text;
        close($file) or die $!;
    }
    unlink("$dir/at_submit");
}
sub submit {
    return if $box eq '';
    add('turns', "$box\0");
    moves();
    (my $echo = $box) =~ s/\n/\n  /g;
    my $tag = slurp('tag');
    $echo =~ s/\[[0-9a-f]{12}\]/[$tag]/ if $tag ne '';
    my $answer = slurp('answer');
    $above .= "\n\n" . ($kind eq 'claude' ? "\xe2\x9d\xaf" : "\xe2\x80\xba") . " $echo\n\n$answer";
    $hint = '' if $answer !~ /API Error/;
    $box = '';
    draw();
}
sub take {
    while ($wire ne '') {
        if ($pasting) {
            last if $wire !~ s/^(.*?)\e\[201~//s;
            (my $text = $1) =~ tr/\r/\n/;
            $box .= $text . slurp('joins');
            unlink("$dir/joins");
            $pasting = 0;
        } elsif ($wire =~ s/^\e\[200~//) {
            $pasting = 1;
        } elsif ("\e[200~" =~ /^\Q$wire\E/) {
            last;
        } elsif ($wire =~ s/^\e\[[0-9;]*[A-Za-z]//) {
            next;
        } elsif ($wire =~ s/^\r//) {
            submit();
        } elsif ($wire =~ s/^\x15//) {
            $box = '';
        } elsif ($wire =~ s/^(.)//s) {
            $box .= $1;
        }
    }
    draw() if !$pasting;
}
print "\e[?2004h";
update();
add('ready', "$$\n");
while (1) {
    update() if -e "$dir/update";
    exit 0 if -e "$dir/quit";
    vec(my $ready = '', fileno(STDIN), 1) = 1;
    next if select($ready, undef, undef, 0.05) <= 0;
    last if !sysread(STDIN, my $bytes, 4096);
    add('wire', $bytes);
    $wire .= $bytes;
    take();
}
"#;

/// The words that Claude draws in its empty box after an error of this class.
const RESEND: &str = "Resend your message to try again";

/// A person's message and the `end` of its turn.
fn turn(kind: &str, end: &str) -> String {
    let mark = if kind == "claude" { '❯' } else { '›' };
    format!("{mark} read the plan and start\n\n{end}")
}

/// The row of a dropped connection as the tool `kind` draws it.
fn error(kind: &str) -> String {
    if kind == "claude" {
        format!("⏺ {LOST}")
    } else {
        format!("■ {CODEX_ERROR}")
    }
}

/// One seat, whose last turn ended on a connection error. So do its next turns.
struct Seat {
    dir: PathBuf,
    pane: String,
    name: String,
    session: String,
}

impl Seat {
    /// The files of the tool `kind`, and the command that runs it.
    fn files(rig: &Rig, name: &str, kind: &str) -> (PathBuf, String) {
        let dir = rig.root.join("seats").join(name);
        fs::create_dir_all(&dir).expect("the files of a seat");
        let bin = dir.join(kind);
        install_claude(&bin);
        let script = dir.join("tool.pl");
        let text = TOOL.replace("__DIR__", &dir.display().to_string());
        executable(&script, &text.replace("__KIND__", kind));
        for (file, text) in [
            ("above", turn(kind, &error(kind))),
            ("answer", error(kind)),
            ("hint", RESEND.to_owned()),
        ] {
            fs::write(dir.join(file), text).expect("the first screen");
        }
        let command = format!("{} {}", bin.display(), script.display());
        (dir, command)
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.dir.join(file), text).expect("a file of the seat");
    }

    /// The tool draws what its files say now.
    fn draw(&self) {
        let update = self.dir.join("update");
        fs::write(&update, "").expect("tell the tool");
        wait_for("the drawn screen", || !update.exists());
        // The pane shows the bytes a moment after the tool wrote them.
        std::thread::sleep(Duration::from_millis(200));
    }

    /// The tool shows this end of the last turn, and these words in its empty box.
    fn shows(&self, above: &str, hint: &str) {
        self.write("above", above);
        self.write("hint", hint);
        self.draw();
    }

    /// Its last turn ended well, and so do its next turns.
    fn is_well(&self) {
        let is_claude = self.dir.join("claude").exists();
        let (kind, done) = if is_claude {
            ("claude", "⏺ Done.")
        } else {
            ("codex", "• Done.")
        };
        self.write("answer", done);
        self.shows(&turn(kind, done), "");
    }

    /// One cycle of `watch` sees the screen without the box, or nothing at all when it
    /// is `blank`. Then the screen is as before, with an empty box.
    fn is_unreadable_once(&self, watch: &mut Watchdog, blank: bool) {
        let above = fs::read_to_string(self.dir.join("above")).expect("the rows of the seat");
        self.write("bottom", "");
        if blank {
            self.write("above", "");
        }
        self.draw();
        watch.step();
        fs::remove_file(self.dir.join("bottom")).expect("the box is back");
        self.write("above", &above);
        self.draw();
    }

    /// One cycle of `watch` sees a turn that runs below `above`. Then it has ended.
    fn runs_once(&self, watch: &mut Watchdog, above: &str) {
        self.write("busy", "");
        self.shows(above, "");
        watch.step();
        fs::remove_file(self.dir.join("busy")).expect("the turn ends");
    }

    /// All turns that were sent to the tool.
    fn turns(&self) -> Vec<String> {
        let text = fs::read_to_string(self.dir.join("turns")).unwrap_or_default();
        text.split_terminator('\0').map(ToOwned::to_owned).collect()
    }

    /// The notices about a stall among them.
    fn notices(&self) -> Vec<String> {
        let mut turns = self.turns();
        turns.retain(|turn| turn.contains(" tries"));
        turns
    }

    /// Every byte that reached the tool.
    fn wire(&self) -> String {
        fs::read_to_string(self.dir.join("wire")).unwrap_or_default()
    }

    /// No key and no paste reached the tool.
    fn is_untouched(&self, why: &str) {
        let wire = self.wire();
        assert!(wire.is_empty(), "{why}: {wire:?}");
    }

    /// Its window gets this many columns.
    fn is_wide(&self, rig: &Rig, columns: &str) {
        rig.tmux(&["resize-window", "-t", &self.pane, "-x", columns, "-y", "45"]);
        self.draw();
    }

    /// Our own turns among them.
    fn goes_on(&self) -> Vec<String> {
        let mut turns = self.turns();
        turns.retain(|turn| turn.contains(API_RETRY_TEXT));
        turns
    }

    fn screen(&self, rig: &Rig) -> String {
        rig.tmux(&["capture-pane", "-p", "-t", &self.pane])
    }
}

/// The journal of the session at `dir`.
fn journal(dir: &Path) -> Vec<Event> {
    let text = fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
    text.lines()
        .map(|line| Event::parse_line(line).expect("a readable row"))
        .collect()
}

/// One more row in the journal of the session at `dir`.
fn writes(dir: &Path, line: &str) {
    let mut file = fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .expect("the journal");
    file.write_all(format!("{line}\n").as_bytes())
        .expect("one more row");
}

/// The rows of `action` for the seat `name`.
fn rows(dir: &Path, action: &str, name: &str) -> Vec<Event> {
    let mut rows = journal(dir);
    rows.retain(|row| row.action == action && row.target.as_deref() == Some(name));
    rows
}

fn tries(dir: &Path, seat: &Seat) -> Vec<Event> {
    rows(dir, API_RETRY_ACTION, &seat.name)
}

/// An ordinary session: one seat for each `(slot, name, tool)`, and the lead of the
/// fixture when none of them is the main one.
fn session(tag: &str, seats: &[(&str, &str, &str)]) -> (Rig, Vec<Seat>) {
    let rig = Rig::new(tag);
    fs::write(
        rig.root.join("config"),
        "[workspace]\nmain = lead\nchat = off\nquota = off\nauto_upgrade = off\n",
    )
    .expect("the configuration");
    let own_lead = seats.iter().any(|(slot, ..)| *slot == "main");
    if own_lead {
        for option in ["@ae_slot", "@ae_agent"] {
            rig.tmux(&["set-option", "-p", "-u", "-t", &rig.tool.pane, option]);
        }
    }
    let mut main = rig.tool.pane.clone();
    let path = rig.tool.dir.join("meta");
    let old = fs::read_to_string(&path).expect("the meta of the fixture");
    let kept: Vec<&str> = old
        .lines()
        .filter(|line| !line.contains("worker.0="))
        .filter(|line| !own_lead || !line.contains(".main="))
        .collect();
    let mut meta = kept.join("\n") + "\n";
    let mut made = Vec::new();
    for &(slot, name, kind) in seats {
        let (dir, command) = Seat::files(&rig, name, kind);
        let pane = window(&rig, &rig.home, name, &command);
        for (option, value) in [("@ae_slot", slot), ("@ae_agent", name)] {
            rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
        }
        let rows =
            format!("seat.{slot}={name}\nagent_bin.{slot}={kind}\nlaunch_id.{slot}=tok-{name}");
        writeln!(meta, "{rows}").expect("the rows of the seat");
        if slot == "main" {
            main.clone_from(&pane);
            rig.tmux(&["set-option", "-t", &rig.home, "@ae_main_pane", &pane]);
        }
        made.push(Seat {
            dir,
            pane,
            name: name.to_owned(),
            session: rig.home.clone(),
        });
    }
    writeln!(meta, "main_pane={main}").expect("a row of the meta");
    fs::write(&path, meta).expect("the seats of the session");
    symlink(env!("CARGO_BIN_EXE_ae"), rig.tool.dir.join("send")).expect("the send helper");
    for seat in &made {
        wait_for("the first screen", || seat.dir.join("ready").exists());
        rig.tmux(&["resize-window", "-t", &seat.pane, "-x", "400", "-y", "45"]);
        seat.draw();
    }
    (rig, made)
}

/// A session with one worker on Claude.
fn worker(tag: &str) -> (Rig, Seat) {
    let (rig, mut seats) = session(tag, &[("worker.1", "builder", "claude")]);
    (rig, seats.remove(0))
}

/// The main seat of another session on the same server. Its last turn ended well.
fn beside(rig: &Rig, session: &str, name: &str, more: &str) -> Seat {
    let (files, command) = Seat::files(rig, session, "claude");
    let at = format!("={session}:");
    let start = format!("exec {command}");
    rig.tmux(&[
        "new-session",
        "-d",
        "-x",
        "400",
        "-y",
        "45",
        "-s",
        session,
        &start,
    ]);
    let pane = rig.tmux(&["list-panes", "-t", &at, "-F", "#{pane_id}"]);
    let pane = pane.trim().to_owned();
    for (option, value) in [("@ae_slot", "main"), ("@ae_agent", name)] {
        rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
    }
    let last = format!("{:0>12}", session.len());
    let uuid = format!("22222222-2222-4222-8222-{last}");
    for (option, value) in [("@ae_session_uuid", &uuid), ("@ae_main_pane", &pane)] {
        rig.tmux(&["set-option", "-t", session, option, value]);
    }
    let dir = rig.root.join("sessions").join(session);
    fs::create_dir_all(&dir).expect("the other session");
    let meta = format!(
        "schema=2\nsession={session}\nsession_id={uuid}\nmode=local\nlayout=vertical\n\
         tmux_server_kind=socket\ntmux_server={}\nseat.main={name}\nagent_bin.main=claude\n\
         launch_id.main=tok-{session}\nmain_pane={pane}\nwork_dir={root}\n\
         config={root}/config\n{more}",
        rig.socket.display(),
        root = rig.root.display(),
    );
    fs::write(dir.join("meta"), meta).expect("the meta of the other session");
    symlink(env!("CARGO_BIN_EXE_ae"), dir.join("send")).expect("its send helper");
    let seat = Seat {
        dir: files,
        pane,
        name: name.to_owned(),
        session: session.to_owned(),
    };
    wait_for("the first screen", || seat.dir.join("ready").exists());
    seat.is_well();
    seat
}

/// A new window of `session` that runs `command` in place of its shell; its pane.
fn window(rig: &Rig, session: &str, name: &str, command: &str) -> String {
    let at = format!("={session}:");
    let start = format!("exec {command}");
    let made = [
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-n",
        name,
        "-t",
        &at,
        &start,
    ];
    rig.tmux(&made).trim().to_owned()
}

/// The watchdog of one session, driven one cycle at a time. It runs in the window
/// `ae-monitor` of that session, as in real life.
struct Watchdog {
    _daemon: OwnedChild,
    stepper: Stepper,
    /// The first cycle ran between these two seconds.
    onset: (i64, i64),
    /// How far each further cycle moves its clock, and how many there were.
    awake: i64,
    cycles: i64,
}

impl Watchdog {
    fn step(&mut self) {
        self.steps(1);
    }

    fn steps(&mut self, count: u64) {
        self.stepper.steps(count);
        self.cycles += i64::try_from(count).expect("a few cycles");
    }

    /// The newest cycle ran between these two seconds of its clock.
    fn latest(&self) -> (i64, i64) {
        let passed = self.awake * self.cycles;
        (self.onset.0 + passed, self.onset.1 + passed)
    }
}

/// Each of its cycles is `awake` more seconds of an awake machine. The first one has
/// run when this returns.
fn watchdog(rig: &Rig, dir: &Path, awake: &str) -> Watchdog {
    watchdog_with(rig, dir, awake, |_| {})
}

/// [`watchdog`] whose command `edit` can still change, as for its environment.
fn watchdog_with(rig: &Rig, dir: &Path, awake: &str, edit: impl FnOnce(&mut Runner)) -> Watchdog {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let channel = format!("api-step-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let session = dir.file_name().expect("a name").to_string_lossy();
    let pane = window(rig, &session, "ae-monitor", "sleep 600");
    let err = fs::File::options()
        .create(true)
        .append(true)
        .open(rig.root.join("watch.err"))
        .expect("the errors of the watchdog");
    let mut cmd = private(ae(), rig, Some(&pane));
    cmd.arg("_watchdog-run")
        .arg(dir)
        .args(["--interval", "1", "--idle-nudge-secs", "0"])
        .args(["--tg-supervise-secs", "0", "--step-channel", &channel])
        .args(["--awake-step-secs", awake])
        .stdout(Stdio::null())
        .stderr(err);
    edit(&mut cmd);
    let before = Timestamp::now().epoch();
    let daemon = cmd.spawn().expect("the watchdog");
    let mut stepper = Stepper::new(&rig.socket, &channel);
    stepper.ready();
    Watchdog {
        _daemon: daemon,
        stepper,
        onset: (before, Timestamp::now().epoch()),
        awake: awake.parse().expect("seconds"),
        cycles: 0,
    }
}

const MINUTE: &str = "60";
const TEN_MINUTES: &str = "600";
const FIFTY_MINUTES: &str = "3000";

/// `met` holds after at most `most` further cycles.
fn within(rig: &Rig, watch: &mut Watchdog, most: u64, why: &str, met: impl Fn() -> bool) {
    for used in 0..=most {
        if met() {
            return;
        }
        if used < most {
            watch.step();
        }
    }
    let said = fs::read_to_string(rig.root.join("watch.err")).unwrap_or_default();
    panic!("{why}: not in {most} cycles: {said}");
}

/// `turn` is ours and nothing else: the first line of a message from the watchdog may
/// stand above it, then come the words and the number that `row` names. That number.
fn is_ours(turn: &str, row: &Event) -> String {
    assert_eq!(row.actor, "watchdog", "{row:?}");
    assert_ne!(row.outcome.as_deref(), Some("refused"), "{row:?}");
    let reference = row.reference.as_deref().unwrap_or_default();
    let number = reference
        .get(reference.len().saturating_sub(12)..)
        .unwrap_or_default();
    let is_hex = |ch: char| ch.is_ascii_digit() || ('a'..='f').contains(&ch);
    assert!(
        number.len() == 12 && number.chars().all(is_hex),
        "{reference:?}"
    );
    let body = turn.strip_prefix("⟦ae:msg from watchdog⟧").unwrap_or(turn);
    assert_eq!(body.trim_start(), format!("{API_RETRY_TEXT} [{number}]"));
    number.to_owned()
}

/// The try number `count` of `seat` comes in at most `most` cycles. All that was sent to
/// the tool so far are our turns, each with one row and a number of its own.
fn goes_on(rig: &Rig, dir: &Path, seat: &Seat, watch: &mut Watchdog, count: usize, most: u64) {
    within(rig, watch, most, "the seat goes on", || {
        seat.turns().len() >= count
    });
    let (turns, rows) = (seat.turns(), tries(dir, seat));
    assert_eq!(
        (turns.len(), rows.len()),
        (count, count),
        "one row a turn: {turns:?} {rows:?}"
    );
    let numbers = turns
        .iter()
        .zip(&rows)
        .map(|(turn, row)| is_ours(turn, row));
    let numbers: BTreeSet<String> = numbers.collect();
    assert_eq!(numbers.len(), count, "a new number each time: {turns:?}");
}

/// What a notice says of its seat: how many tries there were, when a watchdog first saw
/// the error, and the word for what a person must look at.
struct Told<'a> {
    seat: &'a Seat,
    count: usize,
    onset: (i64, i64),
    about: &'a str,
}

/// The tool's box holds a text, or it may hold one.
const BOX: &str = "box";
/// Nothing helped, so the connection itself needs a look.
const CONNECTION: &str = "connection";

impl Told<'_> {
    /// `text` names the seat, its session and window, since when, the tries and what helps.
    fn reads(&self, text: &str) {
        let said = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let tries = format!("{} tries", self.count);
        let (name, pane) = (self.seat.name.as_str(), self.seat.pane.as_str());
        let session = self.seat.session.as_str();
        for part in [session, name, pane, tries.as_str(), self.about] {
            assert!(said.contains(part), "{part}: {text}");
        }
        let (from, to) = self.onset;
        let is_onset = |rest: &str| {
            let time: String = rest.chars().take(20).collect();
            Timestamp::parse(&time).is_some_and(|at| (from..=to).contains(&at.epoch()))
        };
        let since = said.split("since ").skip(1).any(is_onset);
        assert!(since, "since the first sight, {from} to {to}: {text}");
        let said = said.to_lowercase();
        let helps = ["check", "look", "clear", "send", "write", "press", "type"];
        assert!(
            helps.iter().any(|word| said.contains(word)),
            "what helps: {text}"
        );
    }

    /// One notice stands in the journal of `dir`.
    fn is_booked(&self, rig: &Rig, dir: &Path) {
        let told = rows(dir, NOTICE, &self.seat.name);
        let [row] = told.as_slice() else {
            panic!("one notice: {told:?}: {}", self.seat.screen(rig));
        };
        self.reads(row.summary.as_deref().unwrap_or_default());
    }

    /// The lead of the ordinary session was told once, with the same content.
    fn reaches_the_lead(&self, rig: &Rig) {
        let tries = format!("{} tries", self.count);
        wait_for("the notice in the lead's window", || {
            rig.tool.submitted().contains(&tries)
        });
        let text = rig.tool.submitted();
        assert_eq!(text.matches(&tries).count(), 1, "told once: {text}");
        self.reads(&text);
    }

    /// The seat `other` was told once, with the same content.
    fn reaches(&self, other: &Seat) {
        wait_for("the notice in the window of another seat", || {
            !other.notices().is_empty()
        });
        let told = other.notices();
        assert_eq!(told.len(), 1, "{} told once: {told:?}", other.name);
        self.reads(&told[0]);
    }

    /// The owner reads one line of the watchdog in the chat of `dir`, for nobody else.
    fn reaches_the_owner(&self, dir: &Path) {
        let told = owner_lines(dir);
        assert_eq!(told.len(), 1, "one line for the owner: {told:?}");
        self.reads(told[0].summary.as_deref().unwrap_or_default());
    }
}

/// What the watchdog wrote about a stall into the chat of `dir` for the owner.
fn owner_lines(dir: &Path) -> Vec<Event> {
    let mut told = journal(dir);
    told.retain(|row| {
        row.actor == "watchdog"
            && row.action == "chat"
            && row.target.as_deref().is_none_or(str::is_empty)
            && row
                .summary
                .as_deref()
                .unwrap_or_default()
                .contains(" tries")
    });
    told
}

/// The notice comes in at most `most` cycles.
fn is_told(rig: &Rig, dir: &Path, seat: &Seat, watch: &mut Watchdog, most: u64) {
    within(rig, watch, most, "the notice", || {
        !rows(dir, NOTICE, &seat.name).is_empty()
    });
}

fn nobody_is_told(dir: &Path, seat: &Seat, why: &str) {
    let told = rows(dir, NOTICE, &seat.name);
    assert!(told.is_empty(), "{why}: {told:?}");
}

/// The seat itself declared `state` a minute ago.
fn declares(rig: &Rig, dir: &Path, seat: &Seat, slot: &str, state: &str) {
    let session = dir.file_name().expect("a name").to_string_lossy();
    let ts = Timestamp::from_epoch(Timestamp::now().epoch() - 60);
    let name = &seat.name;
    let line = format!(
        "{{\"ts\":\"{ts}\",\"actor\":\"{name}\",\"actor_slot\":\"{slot}\",\"actor_session\":\"{session}\",\"action\":\"state\",\"ref\":\"{state}\",\"summary\":\"the lead must answer the question about the plan first\"}}"
    );
    writes(dir, &line);
    assert!(seat.turns().is_empty(), "SETUP: {}", seat.screen(rig));
}

// ---- the cycles ----

/// The error cut the turn of a seat that waits for another agent. Nobody else will
/// wake it. It goes on after two awake minutes, and then nothing more is typed.
#[test]
fn a_waiting_worker_goes_on_two_minutes_after_its_connection_was_lost() {
    let (rig, seat) = worker("api-worker");
    let dir = rig.tool.dir.clone();
    declares(&rig, &dir, &seat, "worker.1", "waiting-agent");
    seat.write("answer", "⏺ The plan is done.");
    let mut watch = watchdog(&rig, &dir, MINUTE);
    watch.step();
    assert!(tries(&dir, &seat).is_empty(), "one minute is too early");
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    watch.steps(5);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 0);
    nobody_is_told(&dir, &seat, "the turn worked");
}

/// Claude Code 2.1.358 draws the error under another sign and in other words, and its box holds
/// other grey words. A person sees the trouble at once, the seat goes on, and with the next answer
/// the trouble is over.
#[test]
fn errsign_a_worker_goes_on_after_an_error_under_the_new_sign() {
    const BROKEN: &str =
        "∷ API Error: Connection lost mid-response. The response above may be incomplete.";
    let (rig, seat) = worker("api-newsign");
    let dir = rig.tool.dir.clone();
    seat.write("answer", "⏺ The plan is done.");
    seat.shows(&turn("claude", BROKEN), "Send a message to try again");
    // The history keeps the cleared first screen, an error under the old sign.
    rig.tmux(&["clear-history", "-t", &seat.pane]);
    let told = |action: &str| rows(&dir, action, &seat.name).len();
    let mut watch = watchdog(&rig, &dir, MINUTE);
    assert_eq!((told("throttled"), told("throttle-cleared")), (1, 0));
    goes_on(&rig, &dir, &seat, &mut watch, 1, 2);
    watch.steps(2);
    assert_eq!((told("throttled"), told("throttle-cleared")), (1, 1));
    nobody_is_told(&dir, &seat, "the turn worked");
}

/// The two minutes belong to one row. Another error of a later turn has its own.
#[test]
fn another_error_starts_its_own_two_minutes() {
    let (rig, seat) = worker("api-other-row");
    let dir = rig.tool.dir.clone();
    let mut watch = watchdog(&rig, &dir, MINUTE);
    seat.shows(&turn("claude", "⏺ API Error: Overloaded"), RESEND);
    watch.steps(2);
    seat.is_untouched("two minutes after the first row, one after the second");
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
}

#[test]
fn a_codex_colead_that_is_done_goes_on_too() {
    let (rig, seats) = session("api-codex", &[("worker.0", "colead", "codex")]);
    let (dir, seat) = (rig.tool.dir.clone(), &seats[0]);
    declares(&rig, &dir, seat, "worker.0", "done");
    let mut watch = watchdog(&rig, &dir, MINUTE);
    goes_on(&rig, &dir, seat, &mut watch, 1, 2);
}

/// The orchestrator, on the same tool, beside the ordinary session with its lead.
fn orchestrator(tag: &str) -> (Rig, PathBuf, Seat) {
    let rig = Rig::new(tag);
    let (files, command) = Seat::files(&rig, ROLE, "claude");
    let home = rig.root.join("claude-home");
    fs::create_dir_all(home.join("projects")).expect("a conversation store");
    let profile = format!("\"CLAUDE_CONFIG_DIR={} {command}\"", home.display());
    let rig = started(rig, &profile);
    ae::meta::rewrite(&rig.tool.dir, "main_pane", Some(&rig.tool.pane)).expect("the lead's pane");
    let (pane, name) = (row(&rig, "main_pane"), row(&rig, "seat.main"));
    let seat = Seat {
        dir: files,
        pane,
        name,
        session: ROLE.to_owned(),
    };
    rig.tmux(&["resize-window", "-t", &seat.pane, "-x", "400", "-y", "45"]);
    for typed in ["turns", "wire"] {
        let _ = fs::remove_file(seat.dir.join(typed));
    }
    seat.draw();
    let dir = role_dir(&rig);
    (rig, dir, seat)
}

/// The overview of the fleet has its own early way out of the cycle.
#[test]
fn the_orchestrator_goes_on_too() {
    let (rig, dir, seat) = orchestrator("api-role");
    let mut watch = watchdog(&rig, &dir, MINUTE);
    within(&rig, &mut watch, 8, "the orchestrator goes on", || {
        !seat.goes_on().is_empty()
    });
    let (turns, all) = (seat.goes_on(), tries(&dir, &seat));
    let ([turn], [row]) = (turns.as_slice(), all.as_slice()) else {
        panic!("one turn, one row: {turns:?} {all:?}");
    };
    is_ours(turn, row);
}

/// Three tries in six hours, twenty minutes apart. Then the lead hears of it, and a
/// new watchdog knows all that from the journal.
#[test]
fn three_failed_tries_are_told_to_the_lead_and_a_new_watchdog_adds_none() {
    let (rig, seat) = worker("api-bound");
    let dir = rig.tool.dir.clone();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    let told = Told {
        seat: &seat,
        count: 3,
        onset: watch.onset,
        about: CONNECTION,
    };
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    // Ten minutes are too early for the next one, also for a new watchdog.
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.step();
    goes_on(&rig, &dir, &seat, &mut watch, 1, 0);
    for count in 2..=3 {
        goes_on(&rig, &dir, &seat, &mut watch, count, 4);
        watch.step();
        assert_eq!(seat.turns().len(), count, "too early for the next try");
    }
    is_told(&rig, &dir, &seat, &mut watch, 4);
    watch.steps(3);
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.steps(4);
    goes_on(&rig, &dir, &seat, &mut watch, 3, 0);
    told.is_booked(&rig, &dir);
    told.reaches_the_lead(&rig);
}

/// The first try comes after 50 minutes, and each one fails. The last cycle within six
/// hours of it adds no fourth try, and the next cycle does.
#[test]
fn after_six_hours_the_next_tries_begin() {
    let (rig, seat) = worker("api-window");
    let dir = rig.tool.dir.clone();
    let mut watch = watchdog(&rig, &dir, FIFTY_MINUTES);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    watch.steps(7);
    goes_on(&rig, &dir, &seat, &mut watch, 3, 0);
    goes_on(&rig, &dir, &seat, &mut watch, 4, 1);
}

/// A new error proves the last try only below the echo of that very try.
#[test]
fn an_error_below_another_echo_allows_no_further_try() {
    for older in [false, true] {
        let (rig, seat) = worker(if older { "api-older" } else { "api-foreign" });
        let dir = rig.tool.dir.clone();
        let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
        let count = if older {
            goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
            seat.write("tag", &is_ours(&seat.turns()[0], &tries(&dir, &seat)[0]));
            2
        } else {
            seat.write("tag", "0123456789ab");
            1
        };
        goes_on(&rig, &dir, &seat, &mut watch, count, 4);
        watch.steps(8);
        goes_on(&rig, &dir, &seat, &mut watch, count, 0);
        let told = Told {
            seat: &seat,
            count,
            onset: watch.onset,
            about: "",
        };
        told.is_booked(&rig, &dir);
        told.reaches_the_lead(&rig);
    }
}

/// The try did a part of the work before the next error. That is a new error too.
#[test]
fn a_try_that_did_some_work_allows_the_next_one() {
    let (rig, seat) = worker("api-work");
    let dir = rig.tool.dir.clone();
    let work = "⏺ I read the plan.\n\n⏺ Bash(ls)\n  ⎿  a.txt\n     b.txt\n     c.txt";
    seat.write("answer", &format!("{work}\n\n{}", error("claude")));
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    goes_on(&rig, &dir, &seat, &mut watch, 2, 3);
    nobody_is_told(&dir, &seat, "the second try is on its way");
}

/// What one cycle saw of a long try before its error.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Running,
    Idle,
    Nothing,
}

/// The try worked for so long that its echo has left the screen. When the watchdog saw
/// that turn run, the next error is a new one. Work without a running turn proves nothing.
#[test]
fn a_turn_that_was_seen_running_proves_the_try_without_its_echo() {
    for (tag, look) in [
        ("api-seen", Look::Running),
        ("api-idle", Look::Idle),
        ("api-unseen", Look::Nothing),
    ] {
        let (rig, seat) = worker(tag);
        let dir = rig.tool.dir.clone();
        seat.write("answer", "⏺ I read the plan.");
        let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
        goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
        let files: String = (1..=40).fold(String::new(), |rows, at| {
            format!("{rows}\n     file-{at}.txt")
        });
        let work = format!("⏺ Bash(ls)\n  ⎿  file-0.txt{files}");
        match look {
            Look::Running => seat.runs_once(&mut watch, &work),
            Look::Idle => {
                seat.shows(&work, "");
                watch.step();
            }
            Look::Nothing => {}
        }
        seat.shows(&format!("{work}\n\n{}", error("claude")), RESEND);
        let screen = seat.screen(&rig);
        assert!(
            screen.contains(LOST) && !screen.contains(API_RETRY_TEXT),
            "SETUP: the error without the echo: {screen}"
        );
        if look == Look::Running {
            goes_on(&rig, &dir, &seat, &mut watch, 2, 4);
            nobody_is_told(&dir, &seat, "the second try is on its way");
            continue;
        }
        watch.steps(8);
        goes_on(&rig, &dir, &seat, &mut watch, 1, 0);
        // After an idle screen the stall can count as the old one or as a new one.
        let latest = if look == Look::Idle {
            watch.latest().1
        } else {
            watch.onset.1
        };
        let told = Told {
            seat: &seat,
            count: 1,
            onset: (watch.onset.0, latest),
            about: "",
        };
        told.is_booked(&rig, &dir);
        told.reaches_the_lead(&rig);
    }
}

/// A turn that runs after the notice ends the stall. The next failure is a new stall
/// with a notice of its own, but the seat has used up its tries.
#[test]
fn a_new_failure_after_the_notice_is_told_again_without_new_tries() {
    let seats = [
        ("main", "lead", "claude"),
        ("worker.1", "builder", "claude"),
    ];
    let (rig, seats) = session("api-again", &seats);
    let (dir, lead, seat) = (rig.tool.dir.clone(), &seats[0], &seats[1]);
    lead.is_well();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    for (count, most) in [(1, 1), (2, 4), (3, 4)] {
        goes_on(&rig, &dir, seat, &mut watch, count, most);
    }
    is_told(&rig, &dir, seat, &mut watch, 4);
    let first = Told {
        seat,
        count: 3,
        onset: watch.onset,
        about: CONNECTION,
    };
    first.reaches(lead);
    seat.runs_once(&mut watch, &turn("claude", "⏺ I read the file."));
    first.is_booked(&rig, &dir);
    seat.shows(&turn("claude", &error("claude")), RESEND);
    watch.step();
    let second = Told {
        onset: watch.latest(),
        ..first
    };
    let notices = || rows(&dir, NOTICE, &seat.name);
    within(&rig, &mut watch, 4, "the second notice", || {
        notices().len() > 1
    });
    watch.steps(4);
    goes_on(&rig, &dir, seat, &mut watch, 3, 0);
    let booked = notices();
    assert_eq!(booked.len(), 2, "one notice a stall: {booked:?}");
    second.reads(booked[1].summary.as_deref().unwrap_or_default());
    wait_for("the second notice in the lead's window", || {
        lead.notices().len() > 1
    });
    let told = lead.notices();
    assert_eq!(told.len(), 2, "one notice a stall: {told:?}");
    second.reads(&told[1]);
}

#[test]
fn a_seat_with_a_title_and_the_clear_hint_goes_on() {
    let (rig, seat) = worker("api-titled");
    let dir = rig.tool.dir.clone();
    seat.write("title", "");
    seat.draw();
    let mut watch = watchdog(&rig, &dir, MINUTE);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 2);
}

/// Nobody can read the screen for one cycle. The two minutes go on.
#[test]
fn an_unreadable_screen_does_not_restart_the_two_minutes() {
    for (tag, blank) in [("api-nobox", false), ("api-blank", true)] {
        let (rig, seat) = worker(tag);
        let dir = rig.tool.dir.clone();
        let mut watch = watchdog(&rig, &dir, MINUTE);
        seat.is_unreadable_once(&mut watch, blank);
        seat.is_untouched("one minute is too early");
        goes_on(&rig, &dir, &seat, &mut watch, 1, 1);
    }
}

/// An unproven turn stays unproven, for the same watchdog and for the next one.
#[test]
fn an_unreadable_screen_allows_no_second_turn_after_an_unproven_one() {
    for (tag, blank) in [("api-held-nobox", false), ("api-held-blank", true)] {
        let (rig, seat) = worker(tag);
        let dir = rig.tool.dir.clone();
        seat.write("joins", BEHIND);
        let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
        let told = Told {
            seat: &seat,
            count: 1,
            onset: watch.onset,
            about: BOX,
        };
        within(&rig, &mut watch, 3, "a try", || {
            !tries(&dir, &seat).is_empty()
        });
        let first = tries(&dir, &seat);
        let summary = first[0].summary.clone().unwrap_or_default();
        assert!(summary.starts_with("[unconfirmed]"), "SETUP: {first:?}");
        let typed = seat.wire();
        assert!(typed.contains(API_RETRY_TEXT), "SETUP: a paste: {typed:?}");
        let nothing_more = |why: &str| {
            assert_eq!(tries(&dir, &seat).len(), 1, "{why}: no second try");
            assert_eq!(seat.wire(), typed, "{why}: no further byte");
        };
        seat.is_unreadable_once(&mut watch, blank);
        is_told(&rig, &dir, &seat, &mut watch, 2);
        seat.is_unreadable_once(&mut watch, blank);
        watch.steps(4);
        nothing_more("the same watchdog");
        drop(watch);
        let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
        watch.steps(4);
        nothing_more("a new watchdog");
        told.is_booked(&rig, &dir);
        told.reaches_the_lead(&rig);
    }
}

/// The provider fails for all at once. The seats do not all come back in one cycle.
#[test]
fn two_seats_go_on_in_different_cycles() {
    let seats = [
        ("worker.1", "builder", "claude"),
        ("worker.2", "tester", "codex"),
    ];
    let (rig, seats) = session("api-two", &seats);
    let dir = rig.tool.dir.clone();
    let count = || seats.iter().map(|seat| seat.turns().len()).sum::<usize>();
    let mut watch = watchdog(&rig, &dir, MINUTE);
    assert_eq!(count(), 0, "not in the first cycle");
    for _ in 0..8 {
        let before = count();
        watch.step();
        assert!(count() <= before + 1, "one seat a cycle");
    }
    for seat in &seats {
        assert_eq!(
            seat.turns().len(),
            1,
            "{}: {}",
            seat.name,
            seat.screen(&rig)
        );
    }
}

/// What a person types right behind the paste. Both stay in the box, so nobody knows
/// whether the turn was taken.
const BEHIND: &str = " and one more thing";

#[test]
fn an_unproven_turn_is_told_and_never_repeated() {
    let (rig, seat) = worker("api-unproven");
    let dir = rig.tool.dir.clone();
    seat.write("joins", BEHIND);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    let told = Told {
        seat: &seat,
        count: 1,
        onset: watch.onset,
        about: BOX,
    };
    within(&rig, &mut watch, 3, "a try", || {
        !tries(&dir, &seat).is_empty()
    });
    let first = tries(&dir, &seat);
    let summary = first[0].summary.clone().unwrap_or_default();
    assert!(summary.starts_with("[unconfirmed]"), "{first:?}");
    assert!(!seat.dir.join("joins").exists(), "SETUP: a person typed");
    assert!(
        seat.turns().is_empty(),
        "nothing was sent: {:?}",
        seat.turns()
    );
    is_told(&rig, &dir, &seat, &mut watch, 4);
    // The person takes the text away. That proves nothing about the first try.
    seat.draw();
    watch.steps(4);
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.steps(4);
    assert_eq!(tries(&dir, &seat).len(), 1, "no second try");
    assert!(seat.turns().is_empty(), "{:?}", seat.turns());
    told.is_booked(&rig, &dir);
    told.reaches_the_lead(&rig);
}

/// The `send` of the session. The watchdog has decided on a try when it runs. With the
/// file `changes` something happens to the seat first, and then the real helper runs.
/// With the file `refuses` the helper fails once before any input and says these words.
const SEND: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep);
my ($root, $seat, $dir) = ('__ROOT__', '__SEAT__', '__DIR__');
if (($ENV{_AE_EVENT_ACTION} // '') eq '__ACTION__') {
    if (open(my $said, '<', "$root/refuses")) {
        print <$said>;
        close($said);
        unlink("$root/refuses") or die $!;
        exit 1;
    }
    if (unlink("$root/changes")) {
        rename("$dir/meta.next", "$dir/meta");
        rename("$seat/$_.next", "$seat/$_") for qw(busy bottom);
        open(my $update, '>', "$seat/update") or die $!;
        close($update);
        for (1 .. 200) {
            last if !-e "$seat/update";
            sleep(0.05);
        }
        sleep(0.3);
    }
}
exec {'__AE__'} $0, @ARGV or die $!;
"#;

/// The session of `rig` gets [`SEND`] for its worker `seat`.
fn has_a_helper(rig: &Rig, seat: &Seat) {
    let dir = &rig.tool.dir;
    let send = dir.join("send");
    // The helper is a link to the core: remove the link, never write through it.
    fs::remove_file(&send).expect("remove the link of the helper");
    let text = SEND
        .replace("__ROOT__", &rig.root.display().to_string())
        .replace("__SEAT__", &seat.dir.display().to_string())
        .replace("__DIR__", &dir.display().to_string())
        .replace("__ACTION__", API_RETRY_ACTION)
        .replace("__AE__", env!("CARGO_BIN_EXE_ae"));
    fs::write(&send, text).expect("the helper of the session");
    fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).expect("a program");
}

/// A worker whose first try fails in the helper, which says `words`.
fn fails_in_the_helper(tag: &str, words: &str) -> (Rig, Seat, Watchdog) {
    let (rig, seat) = worker(tag);
    has_a_helper(&rig, &seat);
    let refuses = rig.root.join("refuses");
    fs::write(&refuses, words).expect("the words of the helper");
    let mut watch = watchdog(&rig, &rig.tool.dir, TEN_MINUTES);
    within(&rig, &mut watch, 3, "a try", || !refuses.exists());
    seat.is_untouched("nothing was typed");
    (rig, seat, watch)
}

/// What happens to the seat between the decision and the helper.
enum Change<'a> {
    /// A turn runs again.
    Turn,
    /// The seat has another launch.
    Launch,
    /// These rows stand in place of the box, in a window of so many columns.
    Bottom(&'a str, &'a str),
}

fn changes_before_the_paste(tag: &str, change: &Change<'_>) {
    let (rig, seat) = worker(tag);
    has_a_helper(&rig, &seat);
    if let Change::Bottom(_, columns) = change {
        seat.is_wide(&rig, columns);
    }
    // This row is short enough for every window.
    seat.shows(&turn("claude", "⏺ API Error: Overloaded"), RESEND);
    match change {
        Change::Turn => seat.write("busy.next", ""),
        Change::Bottom(rows, _) => seat.write("bottom.next", rows),
        Change::Launch => {
            let meta = fs::read_to_string(rig.tool.dir.join("meta")).expect("the meta");
            let (old, new) = (
                "launch_id.worker.1=tok-builder",
                "launch_id.worker.1=tok-next",
            );
            assert_eq!(meta.matches(old).count(), 1, "SETUP: {meta}");
            fs::write(rig.tool.dir.join("meta.next"), meta.replace(old, new)).expect("the meta");
        }
    }
    let changes = rig.root.join("changes");
    fs::write(&changes, "").expect("arm the helper");
    let mut watch = watchdog(&rig, &rig.tool.dir, MINUTE);
    within(&rig, &mut watch, 3, "a try", || !changes.exists());
    watch.step();
    seat.is_untouched(tag);
}

#[test]
fn a_turn_or_another_launch_before_the_paste_gets_nothing() {
    changes_before_the_paste("api-turn", &Change::Turn);
    changes_before_the_paste("api-launch", &Change::Launch);
}

#[test]
fn a_question_or_a_voice_before_the_paste_gets_nothing() {
    let question =
        include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");
    let at = question
        .find("────")
        .expect("SETUP: the rule over the question");
    changes_before_the_paste("api-question", &Change::Bottom(&question[at..], "80"));
    let voice = include_str!("../fixtures/harness-state/claude-voice-tap-2.1.332-120x50.txt");
    assert!(voice.contains("REC"), "SETUP: a recording");
    changes_before_the_paste("api-voice", &Change::Bottom(voice, "120"));
}

/// Four more minutes go by, and nobody types or tells anything.
fn is_left_alone(rig: &Rig, seat: &Seat, watch: &mut Watchdog, why: &str) {
    watch.steps(4);
    let all = tries(&rig.tool.dir, seat);
    assert!(all.is_empty(), "{why}: {all:?}");
    nobody_is_told(&rig.tool.dir, seat, why);
    seat.is_untouched(why);
}

/// Its last screen still shows the error, but the seat is retired or its tool has ended.
#[test]
fn a_retired_or_a_stopped_seat_is_left_alone() {
    let (rig, seat) = worker("api-retired");
    let mut watch = watchdog(&rig, &rig.tool.dir, MINUTE);
    let path = rig.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("the meta");
    let left: Vec<&str> = meta
        .lines()
        .filter(|row| !row.contains(".worker.1="))
        .collect();
    assert_eq!(left.len() + 3, meta.lines().count(), "SETUP: {meta}");
    let next = rig.tool.dir.join("meta.next");
    fs::write(&next, format!("{}\n", left.join("\n"))).expect("the meta");
    fs::rename(&next, &path).expect("the seat is retired");
    is_left_alone(&rig, &seat, &mut watch, "a retired seat");

    let (rig, seat) = worker("api-stopped");
    let mut watch = watchdog(&rig, &rig.tool.dir, MINUTE);
    rig.tmux(&["set-option", "-p", "-t", &seat.pane, "remain-on-exit", "on"]);
    seat.write("quit", "");
    let ended = ["display-message", "-p", "-t", &seat.pane, "#{pane_dead}"];
    wait_for("the end of the tool", || rig.tmux(&ended).trim() == "1");
    assert!(seat.screen(&rig).contains(LOST), "SETUP: the error stays");
    is_left_alone(&rig, &seat, &mut watch, "a stopped seat");
}

/// ae moves the seat home to its own account. When the move has failed, the seat stays
/// where it is and goes on.
#[test]
fn a_moving_seat_is_left_alone_until_its_move_ends() {
    let (rig, seat) = worker("api-moving");
    let dir = rig.tool.dir.clone();
    let config = rig.root.join("config");
    let text = fs::read_to_string(&config).expect("the configuration");
    fs::write(&config, format!("{text}auto_reseat = on\n")).expect("ae may move seats");
    let key = Timestamp::now();
    let moves = |action: &str, reference: &str| {
        let ts = Timestamp::now();
        writes(
            &dir,
            &format!(
                "{{\"ts\":\"{ts}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"builder\",\"ref\":\"{reference}\",\"summary\":\"the move home\"}}"
            ),
        );
    };
    writes(
        &dir,
        &format!(
            "{{\"ts\":\"{key}\",\"actor\":\"watchdog\",\"action\":\"{RETURN_ACTION}\",\"target\":\"builder\",\"summary\":\"the own account is free again\"}}"
        ),
    );
    moves(ATTEMPT_ACTION, &key.to_string());
    let journal = journal(&dir);
    let open =
        return_episode(&journal, &rig.home, "worker.1", "builder").and_then(|found| found.open);
    assert!(open.is_some(), "SETUP: an open move: {journal:?}");
    let mut watch = watchdog(&rig, &dir, MINUTE);
    is_left_alone(&rig, &seat, &mut watch, "a moving seat");
    moves(FAILED_ACTION, &key.to_string());
    goes_on(&rig, &dir, &seat, &mut watch, 1, 4);
}

#[test]
fn a_refusal_before_any_input_allows_the_next_try_after_twenty_minutes() {
    let (rig, seat, mut watch) =
        fails_in_the_helper("api-refused", "ae-send: retryable-before-submit\n");
    let dir = rig.tool.dir.clone();
    let first = tries(&dir, &seat);
    assert_eq!(first.len(), 1, "one row: {first:?}");
    assert_eq!(first[0].outcome.as_deref(), Some("refused"), "{first:?}");
    watch.step();
    assert_eq!(tries(&dir, &seat).len(), 1, "ten minutes are too early");
    within(&rig, &mut watch, 4, "the next try", || {
        !seat.goes_on().is_empty()
    });
    let all = tries(&dir, &seat);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_ne!(all[1].outcome.as_deref(), Some("refused"), "{all:?}");
}

/// The helper can also fail after it typed. Without its own word there is no proof.
#[test]
fn a_failure_without_a_word_is_an_unproven_turn() {
    let (rig, seat, mut watch) = fails_in_the_helper("api-wordless", "");
    watch.steps(6);
    seat.is_untouched("no second try");
    let told = Told {
        seat: &seat,
        count: 1,
        onset: watch.onset,
        about: BOX,
    };
    told.is_booked(&rig, &rig.tool.dir);
}

/// Every one of these screens stands for half an hour, and nothing is typed there.
#[test]
fn nothing_is_typed_where_the_last_turn_did_not_end_on_a_known_error() {
    let (rig, seat) = worker("api-others");
    let dir = rig.tool.dir.clone();
    let lost = error("claude");
    let cases = [
        (
            "an answer below the error",
            format!("{lost}\n\n⏺ I read the file."),
            "",
        ),
        (
            "an expired login",
            "⏺ Please run /login · API Error: 401 probe authentication_error".to_owned(),
            "Once fixed, resend your message",
        ),
        (
            "a request that is too large",
            "⏺ Request too large (max 32MB). Run /compact, or double press esc to go back."
                .to_owned(),
            "Run /rewind to go back",
        ),
        (
            "an unknown error",
            "⏺ API Error: 529 probe overloaded_error. This is a server-side issue.".to_owned(),
            RESEND,
        ),
        (
            "a usage limit",
            format!("  ⎿  You've hit your session limit · resets 3pm\n\n{lost}"),
            RESEND,
        ),
    ];
    let mut watch = None;
    for (why, end, hint) in cases {
        seat.shows(&turn("claude", &end), hint);
        let watch = watch.get_or_insert_with(|| watchdog(&rig, &dir, TEN_MINUTES));
        watch.steps(3);
        assert!(
            tries(&dir, &seat).is_empty(),
            "{why}: {}",
            seat.screen(&rig)
        );
        seat.is_untouched(why);
    }
    let mut watch = watch.expect("the watchdog");
    // A turn runs again under the old error.
    seat.write("busy", "");
    seat.shows(&turn("claude", &format!("{lost}\n\n❯ go on")), "");
    watch.steps(3);
    assert!(tries(&dir, &seat).is_empty(), "a turn that runs");
    nobody_is_told(&dir, &seat, "nothing to tell");
    // Control: the same seat goes on when its turn ends on the known error.
    fs::remove_file(seat.dir.join("busy")).expect("the turn ends");
    seat.shows(&turn("claude", &lost), RESEND);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 4);
}

/// A person left text in the box. It stays theirs; after half an hour the lead hears
/// of it once. When the box is free the seat goes on.
#[test]
fn a_draft_holds_the_turn_and_is_told_after_half_an_hour() {
    let (rig, seat) = worker("api-draft");
    let dir = rig.tool.dir.clone();
    seat.write("draft", DRAFT);
    seat.draw();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    // From here on, the time of a notice is no longer the time of the first sight.
    wait_for("the next second", || {
        Timestamp::now().epoch() > watch.onset.1
    });
    watch.steps(2);
    nobody_is_told(&dir, &seat, "twenty minutes are too early");
    // The hold is as old as the error or as the first try that it held back.
    is_told(&rig, &dir, &seat, &mut watch, 2);
    watch.steps(4);
    let told = held(&seat, &watch);
    told.is_booked(&rig, &dir);
    told.reaches_the_lead(&rig);
    seat.is_untouched("the draft holds the turn");
    assert!(seat.screen(&rig).contains(DRAFT), "the draft stays");
    seat.write("draft", "");
    seat.draw();
    goes_on(&rig, &dir, &seat, &mut watch, 1, 3);
}

const DRAFT: &str = "and then the tests";

/// The notice of a seat whose box held a draft since the first cycle of `watch`.
fn held<'a>(seat: &'a Seat, watch: &Watchdog) -> Told<'a> {
    Told {
        seat,
        count: 0,
        onset: watch.onset,
        about: BOX,
    }
}

/// A draft holds the turn of `seat` until the notice, and for two more cycles.
fn is_held(rig: &Rig, dir: &Path, seat: &Seat) -> Watchdog {
    seat.write("draft", DRAFT);
    seat.draw();
    let mut watch = watchdog(rig, dir, TEN_MINUTES);
    is_told(rig, dir, seat, &mut watch, 4);
    watch.steps(2);
    seat.is_untouched("the draft holds the turn");
    watch
}

#[test]
fn a_held_orchestrator_is_told_to_the_owner_and_to_the_leads() {
    let (rig, dir, seat) = orchestrator("api-role-held");
    let project = beside(&rig, "project", "lead", "");
    let watch = is_held(&rig, &dir, &seat);
    let told = held(&seat, &watch);
    told.is_booked(&rig, &dir);
    told.reaches_the_owner(&dir);
    told.reaches_the_lead(&rig);
    told.reaches(&project);
}

/// The orchestrator and an unrelated session beside the session of `rig`.
fn neighbours(rig: &Rig) -> (Seat, Seat) {
    (
        beside(rig, "control", "orchestrator", "meta_agent=true\n"),
        beside(rig, "project", "lead", ""),
    )
}

#[test]
fn a_held_colead_is_told_to_the_lead_the_orchestrator_and_the_owner() {
    let (rig, seats) = session("api-colead-held", &[("worker.0", "colead", "codex")]);
    let (control, project) = neighbours(&rig);
    let (dir, seat) = (&rig.tool.dir, &seats[0]);
    let watch = is_held(&rig, dir, seat);
    let told = held(seat, &watch);
    told.is_booked(&rig, dir);
    told.reaches_the_owner(dir);
    told.reaches_the_lead(&rig);
    told.reaches(&control);
    assert!(project.notices().is_empty(), "an unrelated session");
}

#[test]
fn a_held_lead_is_told_to_the_colead_the_orchestrator_and_the_owner() {
    let seats = [("main", "lead", "claude"), ("worker.0", "colead", "codex")];
    let (rig, seats) = session("api-lead-held", &seats);
    let (control, project) = neighbours(&rig);
    let (dir, seat, colead) = (&rig.tool.dir, &seats[0], &seats[1]);
    colead.is_well();
    let watch = is_held(&rig, dir, seat);
    let told = held(seat, &watch);
    told.is_booked(&rig, dir);
    told.reaches_the_owner(dir);
    told.reaches(colead);
    told.reaches(&control);
    assert!(project.notices().is_empty(), "an unrelated session");
}

/// Without a colead and an orchestrator the owner still hears of it.
#[test]
fn a_held_lead_that_is_alone_is_told_to_the_owner() {
    let (rig, seats) = session("api-lead-alone", &[("main", "lead", "claude")]);
    let watch = is_held(&rig, &rig.tool.dir, &seats[0]);
    let told = held(&seats[0], &watch);
    told.is_booked(&rig, &rig.tool.dir);
    told.reaches_the_owner(&rig.tool.dir);
}

/// The agent that started a worker hears of it. Without one, or when it is gone, the
/// lead pair does. The owner is not asked about a worker.
#[test]
fn a_held_worker_is_told_to_its_starter_or_to_the_lead_pair() {
    for (tag, starter) in [
        ("api-starter", "tester"),
        ("api-nobody", ""),
        ("api-gone", "scribe"),
    ] {
        let seats = [
            ("worker.0", "colead", "codex"),
            ("worker.1", "tester", "claude"),
            ("spawned.0", "builder", "claude"),
        ];
        let (rig, seats) = session(tag, &seats);
        let (dir, home) = (&rig.tool.dir, &rig.home);
        let (colead, tester, seat) = (&seats[0], &seats[1], &seats[2]);
        colead.is_well();
        tester.is_well();
        if !starter.is_empty() {
            let slot = if starter == "tester" {
                "worker.1"
            } else {
                "spawned.7"
            };
            let ts = Timestamp::from_epoch(Timestamp::now().epoch() - 60);
            let line = format!(
                "{{\"ts\":\"{ts}\",\"actor\":\"{starter}\",\"actor_slot\":\"{slot}\",\"actor_session\":\"{home}\",\"action\":\"spawn\",\"target\":\"builder\",\"target_slot\":\"spawned.0\",\"target_session\":\"{home}\"}}"
            );
            writes(dir, &line);
        }
        let watch = is_held(&rig, dir, seat);
        let told = held(seat, &watch);
        told.is_booked(&rig, dir);
        if starter == "tester" {
            told.reaches(tester);
            assert!(colead.notices().is_empty(), "only the starter");
            assert!(!rig.tool.submitted().contains(" tries"), "only the starter");
        } else {
            told.reaches_the_lead(&rig);
            told.reaches(colead);
            assert!(tester.notices().is_empty(), "{tag}: not its starter");
        }
        assert!(owner_lines(dir).is_empty(), "{tag}: nothing for the owner");
    }
}
mod draftturn_spec;
pub(crate) mod filestate_spec;
include!("ownerreach_stall.rs");
