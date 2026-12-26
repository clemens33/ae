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
use super::cli::{OwnedChild, ae};
use super::peerrestart_spec::{ROLE, executable, install_claude, private, role_dir, row, started};
use super::relay_chat_spec::wait_for;
use super::watchdog_step::Stepper;
use ae::events::Event;
use ae::time::Timestamp;
use ae::watchdog::{API_RETRY_ACTION, API_RETRY_TEXT, api_failure};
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
}

// ---- the seats ----

/// A copy of perl with the tool's name runs this. It draws the transcript `above`, its
/// input box and its footer, and draws them again when the file `update` comes. A paste
/// stays in the box until a key sends it. The turn then ends with the file `answer`.
/// `joins` holds what a person types right behind a paste, `draft` what stands in the
/// box, `hint` the tool's own words in an empty box, and `busy` says that a turn runs.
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
my $rule = "\xe2\x94\x80" x 400;
my ($dot, $nbsp) = ("\xc2\xb7", "\xc2\xa0");
sub draw {
    (my $text = $box) =~ s/\n/\r\n  /g;
    my @rows = split(/\n/, $above, -1);
    splice(@rows, 0, @rows - 30) if @rows > 30;
    if ($kind eq 'claude') {
        push @rows, '', "\xe2\x9c\xa2 Computing\xe2\x80\xa6 (3s $dot \xe2\x86\x93 3 tokens)" if $busy;
        my $shown = $text ne '' ? "$text\e[7m \e[0m"
            : $hint ne '' ? "\e[7m" . substr($hint, 0, 1) . "\e[0;2m" . substr($hint, 1) . "\e[0m"
            : "\e[7m \e[0m";
        my $stop = $busy ? " $dot esc to interrupt" : '';
        push @rows, '', "\e[38;5;244m$rule", "\e[39m\xe2\x9d\xaf$nbsp$shown", "\e[38;5;244m$rule",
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
sub submit {
    return if $box eq '';
    add('turns', "$box\0");
    (my $echo = $box) =~ s/\n/\n  /g;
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
    vec(my $ready = '', fileno(STDIN), 1) = 1;
    next if select($ready, undef, undef, 0.05) <= 0;
    last if !sysread(STDIN, my $bytes, 4096);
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

    /// All turns that were sent to the tool.
    fn turns(&self) -> Vec<String> {
        let text = fs::read_to_string(self.dir.join("turns")).unwrap_or_default();
        text.split_terminator('\0').map(ToOwned::to_owned).collect()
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

/// The rows of `action` for the seat `name`.
fn rows(dir: &Path, action: &str, name: &str) -> Vec<Event> {
    let mut rows = journal(dir);
    rows.retain(|row| row.action == action && row.target.as_deref() == Some(name));
    rows
}

fn tries(dir: &Path, seat: &Seat) -> Vec<Event> {
    rows(dir, API_RETRY_ACTION, &seat.name)
}

/// An ordinary session: its lead, and one seat for each `(slot, name, tool)`.
fn session(tag: &str, seats: &[(&str, &str, &str)]) -> (Rig, Vec<Seat>) {
    let rig = Rig::new(tag);
    fs::write(
        rig.root.join("config"),
        "[workspace]\nmain = lead\nchat = off\nquota = off\nauto_upgrade = off\n",
    )
    .expect("the configuration");
    let path = rig.tool.dir.join("meta");
    let old = fs::read_to_string(&path).expect("the meta of the fixture");
    let mut meta: String = old
        .lines()
        .filter(|line| !line.contains("worker.0="))
        .map(|line| format!("{line}\n"))
        .collect();
    writeln!(meta, "main_pane={}", rig.tool.pane).expect("a row of the meta");
    let mut made = Vec::new();
    for &(slot, name, kind) in seats {
        let (dir, command) = Seat::files(&rig, name, kind);
        let pane = window(&rig, &rig.home, name, &format!("exec {command}"));
        for (option, value) in [("@ae_slot", slot), ("@ae_agent", name)] {
            rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
        }
        let rows =
            format!("seat.{slot}={name}\nagent_bin.{slot}={kind}\nlaunch_id.{slot}=tok-{name}");
        writeln!(meta, "{rows}").expect("the rows of the seat");
        let name = name.to_owned();
        made.push(Seat { dir, pane, name });
    }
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

/// A new window of `session` that runs `command`; its pane.
fn window(rig: &Rig, session: &str, name: &str, command: &str) -> String {
    let at = format!("={session}:");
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
        command,
    ];
    rig.tmux(&made).trim().to_owned()
}

/// The watchdog of one session, driven one cycle at a time. It runs in the window
/// `ae-monitor` of that session, as in real life.
struct Watchdog {
    _daemon: OwnedChild,
    stepper: Stepper,
}

/// Each of its cycles is `awake` more seconds of an awake machine. The first one has
/// run when this returns.
fn watchdog(rig: &Rig, dir: &Path, awake: &str) -> Watchdog {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let channel = format!("api-step-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let session = dir.file_name().expect("a name").to_string_lossy();
    let pane = window(rig, &session, "ae-monitor", "exec sleep 600");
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
    let daemon = cmd.spawn().expect("the watchdog");
    let mut stepper = Stepper::new(&rig.socket, &channel);
    stepper.ready();
    Watchdog {
        _daemon: daemon,
        stepper,
    }
}

const MINUTE: &str = "60";
const TEN_MINUTES: &str = "600";
const HOUR: &str = "3600";

/// `met` holds after at most `most` further cycles.
fn within(rig: &Rig, watch: &mut Watchdog, most: u64, why: &str, met: impl Fn() -> bool) {
    for used in 0..=most {
        if met() {
            return;
        }
        if used < most {
            watch.stepper.step();
        }
    }
    let said = fs::read_to_string(rig.root.join("watch.err")).unwrap_or_default();
    panic!("{why}: not in {most} cycles: {said}");
}

/// The next try number `count` of `seat` comes in at most `most` cycles, as one turn.
fn goes_on(rig: &Rig, dir: &Path, seat: &Seat, watch: &mut Watchdog, count: usize, most: u64) {
    within(rig, watch, most, "the seat goes on", || {
        seat.goes_on().len() >= count
    });
    let (turns, rows) = (seat.goes_on(), tries(dir, seat));
    assert_eq!(
        (turns.len(), rows.len()),
        (count, count),
        "one row a turn: {turns:?} {rows:?}"
    );
    let (turn, row) = (&turns[count - 1], &rows[count - 1]);
    assert_eq!(row.actor, "watchdog", "{row:?}");
    assert_ne!(row.outcome.as_deref(), Some("refused"), "{row:?}");
    // The number of the try ties the row to its turn, and nothing follows it.
    let reference = row.reference.as_deref().unwrap_or_default();
    let number = reference
        .get(reference.len().saturating_sub(12)..)
        .unwrap_or_default();
    let is_hex = |ch: char| ch.is_ascii_digit() || ('a'..='f').contains(&ch);
    assert!(
        number.len() == 12 && number.chars().all(is_hex),
        "{reference:?}"
    );
    assert!(
        turn.ends_with(&format!("{API_RETRY_TEXT} [{number}]")),
        "{turn:?} {row:?}"
    );
}

/// One notice stands in the journal of `dir`; it names the seat, since when, the
/// `count` of tries and the window to look at.
fn is_told(rig: &Rig, dir: &Path, seat: &Seat, count: usize) -> String {
    let told = rows(dir, NOTICE, &seat.name);
    let [row] = told.as_slice() else {
        panic!("one notice: {told:?}: {}", seat.screen(rig));
    };
    let text = row.summary.clone().unwrap_or_default();
    names(&text, seat, count);
    text
}

fn names(text: &str, seat: &Seat, count: usize) {
    let said = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for part in [&seat.name, &seat.pane, &format!("{count} tries")] {
        assert!(said.contains(part), "{part}: {text}");
    }
    let is_time =
        |rest: &str| Timestamp::parse(&rest.chars().take(20).collect::<String>()).is_some();
    assert!(
        said.split("since ").skip(1).any(is_time),
        "since when: {text}"
    );
}

/// The lead of the ordinary session was told once, with the same content.
fn lead_is_told(rig: &Rig, seat: &Seat, count: usize) {
    wait_for("the notice in the lead's window", || {
        rig.tool.submitted().contains(&format!("{count} tries"))
    });
    let text = rig.tool.submitted();
    let said = text.matches(&format!("{count} tries")).count();
    assert_eq!(said, 1, "told once: {text}");
    names(&text, seat, count);
}

/// The seat itself declared `state` a minute ago.
fn declares(rig: &Rig, dir: &Path, seat: &Seat, slot: &str, state: &str) {
    let session = dir.file_name().expect("a name").to_string_lossy();
    let ts = Timestamp::from_epoch(Timestamp::now().epoch() - 60);
    let name = &seat.name;
    let line = format!(
        "{{\"ts\":\"{ts}\",\"actor\":\"{name}\",\"actor_slot\":\"{slot}\",\"actor_session\":\"{session}\",\"action\":\"state\",\"ref\":\"{state}\",\"summary\":\"the lead must answer the question about the plan first\"}}\n"
    );
    let mut file = fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .expect("the journal");
    file.write_all(line.as_bytes()).expect("one more row");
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
    watch.stepper.step();
    assert!(tries(&dir, &seat).is_empty(), "one minute is too early");
    goes_on(&rig, &dir, &seat, &mut watch, 1, 3);
    assert_eq!(seat.turns().len(), 1, "one turn: {:?}", seat.turns());
    watch.stepper.steps(5);
    assert_eq!(tries(&dir, &seat).len(), 1, "the turn worked");
    assert!(rows(&dir, NOTICE, &seat.name).is_empty(), "nothing to tell");
}

#[test]
fn a_codex_colead_that_is_done_goes_on_too() {
    let (rig, seats) = session("api-codex", &[("worker.0", "colead", "codex")]);
    let (dir, seat) = (rig.tool.dir.clone(), &seats[0]);
    declares(&rig, &dir, seat, "worker.0", "done");
    let mut watch = watchdog(&rig, &dir, MINUTE);
    goes_on(&rig, &dir, seat, &mut watch, 1, 4);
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
    };
    rig.tmux(&["resize-window", "-t", &seat.pane, "-x", "400", "-y", "45"]);
    let _ = fs::remove_file(seat.dir.join("turns"));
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
    assert_eq!(
        tries(&dir, &seat).len(),
        1,
        "one row: {:?}",
        tries(&dir, &seat)
    );
}

/// Three tries in six hours, twenty minutes apart. Then the lead hears of it, and a
/// new watchdog knows all that from the journal.
#[test]
fn three_failed_tries_are_told_to_the_lead_and_a_new_watchdog_adds_none() {
    let (rig, seat) = worker("api-bound");
    let dir = rig.tool.dir.clone();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 3);
    // Ten minutes are too early for the next one, also for a new watchdog.
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.stepper.step();
    assert_eq!(seat.goes_on().len(), 1, "too early for the second try");
    for count in 2..=3 {
        goes_on(&rig, &dir, &seat, &mut watch, count, 5);
        watch.stepper.step();
        assert_eq!(seat.goes_on().len(), count, "too early for the next try");
    }
    within(&rig, &mut watch, 4, "the notice", || {
        !rows(&dir, NOTICE, &seat.name).is_empty()
    });
    watch.stepper.steps(3);
    is_told(&rig, &dir, &seat, 3);
    lead_is_told(&rig, &seat, 3);
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.stepper.steps(4);
    assert_eq!(seat.goes_on().len(), 3, "the new watchdog adds none");
    is_told(&rig, &dir, &seat, 3);
    lead_is_told(&rig, &seat, 3);
}

#[test]
fn after_six_hours_the_next_tries_begin() {
    let (rig, seat) = worker("api-window");
    let dir = rig.tool.dir.clone();
    let mut watch = watchdog(&rig, &dir, HOUR);
    goes_on(&rig, &dir, &seat, &mut watch, 1, 3);
    watch.stepper.steps(4);
    let count = seat.goes_on().len();
    assert!(
        (2..=3).contains(&count),
        "at most three in five hours: {count}"
    );
    within(&rig, &mut watch, 8, "the next window", || {
        seat.goes_on().len() >= 4
    });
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
    let count = || seats.iter().map(|seat| seat.goes_on().len()).sum::<usize>();
    let mut watch = watchdog(&rig, &dir, MINUTE);
    assert_eq!(count(), 0, "not in the first cycle");
    for _ in 0..8 {
        let before = count();
        watch.stepper.step();
        assert!(count() <= before + 1, "one seat a cycle");
    }
    for seat in &seats {
        assert_eq!(
            seat.goes_on().len(),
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
    within(&rig, &mut watch, 4, "the notice", || {
        !rows(&dir, NOTICE, &seat.name).is_empty()
    });
    // The person takes the text away. That proves nothing about the first try.
    seat.draw();
    watch.stepper.steps(4);
    drop(watch);
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.stepper.steps(4);
    assert_eq!(tries(&dir, &seat).len(), 1, "no second try");
    assert!(seat.turns().is_empty(), "{:?}", seat.turns());
    is_told(&rig, &dir, &seat, 1);
    lead_is_told(&rig, &seat, 1);
}

/// The `send` of the session. It fails one try before any input, and says so in the
/// helper's own words when the file `refuses` holds them.
const SEND: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $file = '__ROOT__/refuses';
if (($ENV{_AE_EVENT_ACTION} // '') eq '__ACTION__' && open(my $said, '<', $file)) {
    print <$said>;
    close($said);
    unlink($file) or die $!;
    exit 1;
}
exec {'__AE__'} $0, @ARGV or die $!;
"#;

/// A worker whose first try fails in the helper, which says `words`.
fn fails_in_the_helper(tag: &str, words: &str) -> (Rig, Seat, Watchdog) {
    let (rig, seat) = worker(tag);
    let send = rig.tool.dir.join("send");
    // The helper is a link to the core: remove the link, never write through it.
    fs::remove_file(&send).expect("remove the link of the helper");
    let text = SEND
        .replace("__ROOT__", &rig.root.display().to_string())
        .replace("__ACTION__", API_RETRY_ACTION)
        .replace("__AE__", env!("CARGO_BIN_EXE_ae"));
    fs::write(&send, text).expect("the helper that fails once");
    fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).expect("a program");
    let refuses = rig.root.join("refuses");
    fs::write(&refuses, words).expect("the words of the helper");
    let mut watch = watchdog(&rig, &rig.tool.dir, TEN_MINUTES);
    within(&rig, &mut watch, 3, "a try", || !refuses.exists());
    assert!(
        seat.turns().is_empty(),
        "nothing was typed: {:?}",
        seat.turns()
    );
    (rig, seat, watch)
}

#[test]
fn a_refusal_before_any_input_allows_the_next_try_after_twenty_minutes() {
    let (rig, seat, mut watch) =
        fails_in_the_helper("api-refused", "ae-send: retryable-before-submit\n");
    let dir = rig.tool.dir.clone();
    let first = tries(&dir, &seat);
    assert_eq!(first.len(), 1, "one row: {first:?}");
    assert_eq!(first[0].outcome.as_deref(), Some("refused"), "{first:?}");
    watch.stepper.step();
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
    watch.stepper.steps(6);
    assert!(seat.turns().is_empty(), "no second try: {:?}", seat.turns());
    is_told(&rig, &rig.tool.dir, &seat, 1);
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
        watch.stepper.steps(3);
        assert!(
            tries(&dir, &seat).is_empty(),
            "{why}: {}",
            seat.screen(&rig)
        );
        assert!(seat.goes_on().is_empty(), "{why}: {:?}", seat.turns());
    }
    let mut watch = watch.expect("the watchdog");
    // A turn runs again under the old error.
    seat.write("busy", "");
    seat.shows(&turn("claude", &format!("{lost}\n\n❯ go on")), "");
    watch.stepper.steps(3);
    assert!(tries(&dir, &seat).is_empty(), "a turn that runs");
    assert!(rows(&dir, NOTICE, &seat.name).is_empty(), "nothing to tell");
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
    seat.write("draft", "and then the tests");
    seat.draw();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    watch.stepper.steps(2);
    assert!(
        rows(&dir, NOTICE, &seat.name).is_empty(),
        "twenty minutes are too early"
    );
    within(&rig, &mut watch, 3, "the notice", || {
        !rows(&dir, NOTICE, &seat.name).is_empty()
    });
    watch.stepper.steps(4);
    is_told(&rig, &dir, &seat, 0);
    lead_is_told(&rig, &seat, 0);
    assert!(
        seat.turns().is_empty(),
        "nothing was sent: {:?}",
        seat.turns()
    );
    assert!(
        seat.screen(&rig).contains("and then the tests"),
        "the draft stays"
    );
    seat.write("draft", "");
    seat.draw();
    goes_on(&rig, &dir, &seat, &mut watch, 1, 4);
}

/// The text for the owner: a line of the watchdog in the chat of `dir`, for nobody else.
fn owner_is_told(dir: &Path, seat: &Seat) {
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
    assert_eq!(told.len(), 1, "one line for the owner: {told:?}");
    names(told[0].summary.as_deref().unwrap_or_default(), seat, 0);
}

#[test]
fn a_held_orchestrator_is_told_to_the_owner_and_to_the_leads() {
    let (rig, dir, seat) = orchestrator("api-role-held");
    seat.write("draft", "and then the tests");
    seat.draw();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    within(&rig, &mut watch, 6, "the notice", || {
        !rows(&dir, NOTICE, &seat.name).is_empty()
    });
    watch.stepper.steps(3);
    is_told(&rig, &dir, &seat, 0);
    owner_is_told(&dir, &seat);
    lead_is_told(&rig, &seat, 0);
    assert!(seat.goes_on().is_empty(), "{:?}", seat.turns());
}

#[test]
fn a_held_colead_is_told_to_the_owner_and_to_the_lead() {
    let (rig, seats) = session("api-colead-held", &[("worker.0", "colead", "codex")]);
    let (dir, seat) = (rig.tool.dir.clone(), &seats[0]);
    seat.write("draft", "and then the tests");
    seat.draw();
    let mut watch = watchdog(&rig, &dir, TEN_MINUTES);
    within(&rig, &mut watch, 6, "the notice", || {
        !rows(&dir, NOTICE, &seat.name).is_empty()
    });
    is_told(&rig, &dir, seat, 0);
    owner_is_told(&dir, seat);
    lead_is_told(&rig, seat, 0);
}
