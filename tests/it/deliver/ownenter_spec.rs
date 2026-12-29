//! FROZEN ACCEPTANCE (ownenter): ae presses Enter only while the box shows ae's own paste.
//!
//! ae saw an empty box, pasted, and pressed Enter without a look at what the box held by then. A
//! panel that had opened in between took that Enter. So did a draft that the client put back into
//! the box after the first Enter.
//!
//! The ruling: ae saw the box empty before its paste, and before every Enter the box shows that
//! paste: the client's own chip of the right kind and count, or text whose visible rows are one
//! contiguous part of the payload. A box that still reads empty when the wait is over holds nothing
//! foreign and gets its first Enter. Anything else gets no key, and ae says so. An old chip is sent
//! by nobody but the person at the pane. An interrupt and a launch keep their path for now.
//!
//! The frames are recordings of Claude Code 2.1.358 and codex-cli 0.180.0, each with ae's real
//! payload (`tests/fixtures/own-enter/README.md`). A tmux shim on the sender's `PATH` makes every
//! change of the screen an effect of one of ae's own calls: its paste, an Enter, or a read. The
//! bytes that reached the client are the witness.
//!
//! RED on `59d56f319`, because a key goes out that must not, or goes out too early: every test but
//! the guards. The guards are GREEN there and hold the change back from doing too much: every
//! `lands_*` test, the swallowed Enter, the box that stays empty or is filled late, the interrupt
//! and the number of screen reads.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files and a private tmux shim, beside the assertions"
)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use ae::json::{self, Value};

use super::enterprompt_spec::run;
use super::{HUMAN_REQUEST, Rig};
use crate::app_writer_spec::Rig as Writer;

/// The same exchange beside an open side chat of Codex.
mod sidesplit_spec;

/// The frozen words of a stop before any Enter.
pub(super) const HELD: &str = "Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.";
/// The frozen words of an open end after an Enter.
const UNCONFIRMED: &str = "Submission unconfirmed. Check before resending.";

/// What a helper returned: exit code, stdout and stderr.
type Said = (Option<i32>, String, String);
/// When the pane draws a frame: `paste` once the paste is in, `enter-N` once the N-th Enter is in.
/// Before the first Enter also `read-N`, right before the N-th screen read after the paste, and
/// `late-MS`, right before the first read that comes MS milliseconds after it.
type Step<'a> = (&'a str, &'a str);

const DEFER: (&str, &str) = ("AE_SEND_DEFER_SEC", "1");

/// One recorded exchange: the client and its pane, the payload, and what the client draws before the
/// paste, once it is in, and after the Enter.
#[derive(Clone, Copy)]
struct Scene {
    name: &'static str,
    tool: &'static str,
    size: [&'static str; 2],
    payload: &'static str,
    clear: &'static str,
    pasted: &'static str,
    after: &'static str,
}

impl Scene {
    /// The words of the message, without the line ae puts above them.
    fn body(&self) -> &'static str {
        let (_, words) = self
            .payload
            .split_once('\n')
            .expect("setup: ae's own line stands above the words");
        words
    }
}

macro_rules! frame {
    ($tool:literal, $name:literal) => {
        include_str!(concat!(
            "../../fixtures/own-enter/",
            $tool,
            "-",
            $name,
            ".esc"
        ))
    };
}

macro_rules! scene {
    ($tool:literal, $name:literal, $size:expr, $payload:literal, $clear:literal, $after:literal) => {
        Scene {
            name: concat!($tool, "-", $name),
            tool: $tool,
            size: $size,
            payload: include_str!(concat!("../../fixtures/own-enter/", $payload, ".txt")),
            clear: frame!($tool, $clear),
            pasted: frame!($tool, $name),
            after: frame!($tool, $after),
        }
    };
}

const WIDE: [&str; 2] = ["120", "40"];
const SMALL: [&str; 2] = ["80", "24"];
/// So narrow that both clients break the chip of a long paste onto a second row.
const NARROW: [&str; 2] = ["28", "40"];

const CLAUDE: Scene = scene!("claude", "plain", WIDE, "plain", "clear", "clear");
const CODEX: Scene = scene!("codex", "plain", WIDE, "plain", "clear", "clear");
const CLAUDE_LONG: Scene = scene!("claude", "long", WIDE, "long", "clear", "clear");
const CODEX_LONG: Scene = scene!("codex", "long", WIDE, "long", "clear", "clear");
/// A message of one long paragraph. ae's own line above it makes that one line break, and Claude
/// writes the noun of its chip in the singular: `+1 line`.
const CLAUDE_SINGLE: Scene = scene!("claude", "single", WIDE, "single", "clear", "clear");
const CLAUDE_ROWS: Scene = scene!("claude", "wrapped", WIDE, "wrapped", "clear", "clear");
const CODEX_ROWS: Scene = scene!("codex", "wrapped", WIDE, "wrapped", "clear", "clear");
/// A panel of Claude that asks the person. Once it is closed, the paste stands in the box.
const QUESTION: Scene = scene!(
    "claude",
    "question",
    WIDE,
    "plain",
    "question-clear",
    "question-closed"
);
/// Codex asks to run a command. It takes the paste for nothing, and an Enter for a yes.
const APPROVAL: Scene = scene!(
    "codex",
    "approval",
    WIDE,
    "plain",
    "approval-clear",
    "approval-closed"
);
/// The history search of Codex opened between the look at the empty box and the paste. It holds the
/// paste in its own field, below a box that stays empty.
const SEARCH: Scene = scene!("codex", "search", WIDE, "plain", "clear", "search-closed");
/// A person stashed a draft in Claude, which puts it back once a message is submitted.
const STASH: Scene = scene!(
    "claude",
    "stash",
    WIDE,
    "plain",
    "stash-clear",
    "stash-after"
);
/// The same while a turn runs: the message is queued, and the draft comes back.
const STASH_BUSY: Scene = scene!(
    "claude",
    "stash-busy",
    WIDE,
    "plain",
    "stash-busy-clear",
    "stash-busy-after"
);

/// Each frame is drawn by one of ae's own tmux calls, before that call returns.
const SHIM: &str = r#"#!/usr/bin/perl
use strict; use warnings; use Time::HiRes qw(time);
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    my $opt = $ARGV[$i++];
    ++$i if $opt eq '-S' || $opt eq '-L' || $opt eq '-f';
}
my @global = @ARGV[0 .. $i - 1];
my $cmd = $ARGV[$i] // '';
sub note {
    open my $f, '>>', $ENV{OE_TRACE} or die "setup: trace: $!";
    print $f "$_[0]\n" or die "setup: trace write: $!";
    close $f or die "setup: trace close: $!";
}
# The client first takes every byte it was given, then draws, then answers.
sub show {
    my ($when) = @_;
    my $next = "$ENV{OE_STEPS}/$when";
    return unless -e $next;
    rename $next, $ENV{OE_CONTROL} or die "setup: $when: $!";
    open my $f, '>', "$ENV{OE_CONTROL}.drain" or die "setup: drain: $!";
    close $f or die "setup: drain close: $!";
    system { $ENV{OE_TMUX} } $ENV{OE_TMUX}, @global, 'wait-for', "$ENV{OE_CONTROL}.ack";
    die "setup: the client never drew $when" if $?;
    note("drawn $when");
}
# The bytes ae hands tmux for a paste: kept, then passed on.
if ($cmd eq 'load-buffer') {
    binmode STDIN;
    my $bytes = do { local $/; <STDIN> };
    open my $keep, '>:raw', "$ENV{OE_TRACE}.loaded" or die "setup: loaded: $!";
    print $keep $bytes or die "setup: loaded write: $!";
    close $keep or die "setup: loaded close: $!";
    open my $into, '|-', $ENV{OE_TMUX}, @ARGV or die "setup: load: $!";
    binmode $into;
    print $into $bytes or die "setup: load write: $!";
    close $into;
    exit($? ? 1 : 0);
}
open my $trace, '<', $ENV{OE_TRACE} or die "setup: trace read: $!";
chomp(my @said = <$trace>);
close $trace;
my ($pasted, $reads, $enters) = (undef, 0, 0);
for my $row (@said) {
    if ($row =~ /^paste ([0-9.]+)\z/) { ($pasted, $reads, $enters) = ($1, 0, 0) }
    ++$reads if $row eq 'read';
    ++$enters if $row eq 'enter';
}
if ($cmd eq 'capture-pane') {
    if (defined $pasted && !$enters) {
        show('read-' . ($reads + 1));
        for my $late (glob "$ENV{OE_STEPS}/late-*") {
            my ($ms) = $late =~ /late-([0-9]+)\z/;
            show("late-$ms") if (time() - $pasted) * 1000 >= $ms;
        }
    }
    note('read');
}
my $event = $cmd eq 'paste-buffer' ? 'paste' : $cmd ne 'send-keys' ? '' : $ARGV[-1] eq 'Enter' ? 'enter' : 'key';
if ($event eq '') { exec { $ENV{OE_TMUX} } $ENV{OE_TMUX}, @ARGV; die "setup: exec: $!"; }
system { $ENV{OE_TMUX} } $ENV{OE_TMUX}, @ARGV;
exit 1 if $?;
note($event eq 'paste' ? 'paste ' . time() : $event);
show('paste') if $event eq 'paste';
show('enter-' . ($enters + 1)) if $event eq 'enter';
exit 0;
"#;

/// `frame` as the stand-in draws it. Codex puts its dim arrow in the last column, under the end of
/// the rule above. A tmux that counts a joined emoji wider would push counted blanks past that
/// column, so the arrow gets the column by address. Claude's arrow, on a rule row, has one blank.
fn placed(frame: &str) -> String {
    let Some((before, after)) = frame.split_once("  \u{1b}[2m\u{2191}") else {
        return frame.to_owned();
    };
    let mut above = before
        .lines()
        .rev()
        .map(|row| row.matches('\u{2500}').count());
    let column = above.find(|rule| *rule > 0).expect("setup: a rule");
    let row = before.trim_end_matches(' ');
    format!("{row}\u{1b}[{column}G\u{1b}[2m\u{2191}{after}")
}

/// The environment that puts the shim before tmux, armed with `steps`.
fn shim(rig: &Rig, steps: &[Step<'_>]) -> Vec<(String, String)> {
    let inherited = std::env::var_os("PATH").expect("setup: PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("setup: a real tmux");
    let bin = rig.scratch.join("oe-bin");
    fs::create_dir_all(&bin).expect("setup: shim directory");
    let path = bin.join("tmux");
    fs::write(&path, SHIM).expect("setup: shim");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("setup: executable shim");
    crate::warm::script(&path);
    let armed = rig.scratch.join("oe-steps");
    let _ = fs::remove_dir_all(&armed);
    fs::create_dir_all(&armed).expect("setup: steps");
    for (when, frame) in steps {
        fs::write(armed.join(when), placed(frame)).expect("setup: step");
    }
    let trace = rig.scratch.join("oe.trace");
    fs::write(&trace, "").expect("setup: trace");
    [
        (
            "PATH",
            format!("{}:{}", bin.display(), inherited.to_string_lossy()),
        ),
        ("OE_TMUX", real.display().to_string()),
        ("OE_TRACE", trace.display().to_string()),
        ("OE_STEPS", armed.display().to_string()),
        (
            "OE_CONTROL",
            rig.scratch.join("control").display().to_string(),
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// A seat of `scene`'s client in a pane of the recorded size, on its clear frame. It shows the
/// recorded frames alone, so nothing but a step draws the paste.
fn seat(tag: &str, scene: &Scene) -> Rig {
    let rig = Rig::with_frame(tag, scene.tool, &placed(scene.clear));
    fs::write(rig.scratch.join("control.frames-only"), "").expect("setup: the recorded frames");
    let [columns, rows] = scene.size;
    let resize = [
        "resize-window",
        "-t",
        &rig.session,
        "-x",
        columns,
        "-y",
        rows,
    ];
    assert!(rig.tmux(&resize).0, "setup: the recorded size");
    rig.frame_barrier();
    rig
}

/// Run one helper while the pane draws `steps`.
fn through(
    rig: &Rig,
    (verb, tail): (&str, &[&str]),
    steps: &[Step<'_>],
    extra: &[(&str, &str)],
) -> Said {
    let mut envs = shim(rig, steps);
    envs.extend(
        extra
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    run(rig, verb, tail, &envs)
}

/// Send `scene`'s message, and prove that the recorded payload is what ae pasted.
fn send(rig: &Rig, scene: &Scene, steps: &[Step<'_>]) -> Said {
    let said = through(rig, (ae::cli::SEND, &["tui", scene.body()]), steps, &[]);
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    assert!(
        wire.contains(&scene.payload.replace('\n', "\r")),
        "setup: {} was recorded with another payload: {wire:?} {}",
        scene.name,
        said.2
    );
    said
}

/// What reached the client, in order: `P` a paste, `E` an Enter, `X` an Escape, and any other key as
/// itself.
fn reached(rig: &Rig) -> String {
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    let mut seen = String::new();
    let mut rest = wire.as_str();
    while let Some((before, after)) = rest.split_once("\u{1b}[200~") {
        let (_, left) = after
            .split_once("\u{1b}[201~")
            .expect("setup: a whole paste");
        seen.push_str(before);
        seen.push('P');
        rest = left;
    }
    seen.push_str(rest);
    seen.replace('\r', "E").replace('\u{1b}', "X")
}

/// ae's own tmux calls and the frames they drew, in order.
fn trace(rig: &Rig) -> Vec<String> {
    fs::read_to_string(rig.scratch.join("oe.trace"))
        .expect("setup: the trace")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// `enters` Enters went out, and the pane was read between each two of them. A read says that ae
/// looked, never that the look decided: the foreign frames prove that.
fn looked_before_each_enter(rig: &Rig, enters: usize) {
    let mut calls = trace(rig);
    calls.retain(|row| row == "enter" || row == "read");
    let sent = calls.iter().filter(|row| *row == "enter").count();
    assert_eq!(
        sent, enters,
        "setup: every Enter is in the trace: {calls:?}"
    );
    assert!(
        !calls.windows(2).any(|pair| pair == ["enter", "enter"]),
        "an Enter follows an Enter without a look: {calls:?}"
    );
}

/// Draw `frame` now, as a person at the pane would make the client do.
fn redraw(rig: &Rig, frame: &str) {
    fs::write(rig.scratch.join("control"), placed(frame)).expect("setup: the next frame");
    rig.frame_barrier();
}

/// The id of the request a stopped question keeps, on either stream.
pub(super) fn request_id(stdout: &str, stderr: &str) -> String {
    [stdout, stderr]
        .iter()
        .flat_map(|stream| stream.split_whitespace())
        .map(|word| word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric()))
        .find(|word| ae::tracked::is_request_id(word))
        .unwrap_or_else(|| panic!("no request id: {stdout} {stderr}"))
        .to_owned()
}

fn told_sent(rig: &Rig, (code, stdout, stderr): &Said) {
    assert_eq!(*code, Some(0), "{stderr}");
    assert_eq!(
        *stdout,
        format!("send to tui (pane {}): outcome: sent\n", rig.pane),
        "{stderr}"
    );
}

/// A stop before the first Enter, end to end: one paste and no key, a status that is no success and
/// not the open end of an Enter, the frozen words, and the body to recover.
fn told_held(rig: &Rig, (code, stdout, stderr): &Said, body: &str) {
    assert_eq!(reached(rig), "P", "one paste and no key: {stderr}");
    assert!(
        code.is_some_and(|code| code != 0),
        "a stop is no success: {code:?} {stderr}"
    );
    assert_eq!(
        stderr.matches(HELD).count(),
        1,
        "the frozen words, once: {stderr}"
    );
    for other in [
        UNCONFIRMED,
        "It may have landed",
        "Nothing pasted",
        "nothing was pasted",
        "Re-send.",
        "ae will retry",
    ] {
        assert!(
            !stderr.contains(other),
            "contrary words {other:?}: {stderr}"
        );
    }
    for outcome in ["outcome: sent", "outcome: uncertain"] {
        assert!(!stdout.contains(outcome), "{stdout} {stderr}");
    }
    let path = stderr
        .split("preserved at ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("the body to recover is not named: {stderr}"))
        .trim_end_matches(['.', ';', ',']);
    let kept = fs::read_to_string(path).unwrap_or_else(|why| panic!("{path}: {why}: {stderr}"));
    assert!(kept.contains(body), "the whole message is kept: {kept}");
}

/// The paste is in, and the pane shows `drawn`.
fn stops(tag: &str, scene: &Scene, drawn: &str) -> (Rig, Said) {
    let rig = seat(tag, scene);
    let said = send(&rig, scene, &[("paste", drawn)]);
    told_held(&rig, &said, scene.body());
    (rig, said)
}

/// `frame` with `words` typed into its empty Claude box.
fn typed(frame: &str, words: &str) -> String {
    let drawn = frame.replace("❯\u{a0}", &format!("❯\u{a0}{words}"));
    assert_ne!(drawn, frame, "setup: the words stand in the box");
    drawn
}

/// `frame` with the two rows that hold `one` and `other` in each other's place.
fn swapped(frame: &str, one: &str, other: &str) -> String {
    let mut rows: Vec<_> = frame.split('\n').collect();
    let at = |words: &str| {
        rows.iter()
            .rposition(|row| row.contains(words))
            .unwrap_or_else(|| panic!("setup: no row holds {words:?}"))
    };
    let (first, second) = (at(one), at(other));
    rows.swap(first, second);
    rows.join("\n")
}

/// `frame` up to and with the first row of its box: the client is still drawing.
fn half(frame: &str) -> String {
    let rows: Vec<_> = frame.split('\n').collect();
    let first = rows
        .iter()
        .rposition(|row| row.contains("⟦ae:msg from tui⟧"))
        .expect("setup: the first row of the paste");
    rows[..=first].join("\n")
}

// ---- before the first Enter: anything but the own paste gets no key ------------------------------

#[test]
fn a_claude_question_that_took_the_paste_gets_no_enter() {
    let _ = stops("oe-question", &QUESTION, QUESTION.pasted);
}

#[test]
fn a_codex_approval_that_opened_before_the_paste_gets_no_enter() {
    let _ = stops("oe-approval", &APPROVAL, APPROVAL.pasted);
}

#[test]
fn a_paste_that_went_into_the_history_search_gets_no_enter() {
    let _ = stops("oe-search", &SEARCH, SEARCH.pasted);
}

/// A text whose marks the client draws in another way may pass a comparison that fails. That is for
/// a box that shows it, never for a panel that stands in its place.
#[test]
fn a_question_gets_no_enter_for_a_text_with_combining_marks_either() {
    for (tag, panel) in [("oe-marks", QUESTION), ("oe-cxmarks", APPROVAL)] {
        let marks = Scene {
            payload: include_str!("../../fixtures/own-enter/accents.txt"),
            ..panel
        };
        let _ = stops(tag, &marks, panel.pasted);
    }
}

#[test]
fn a_person_who_types_at_either_end_of_the_paste_gets_no_enter() {
    for (tag, scene, drawn) in [
        ("oe-front", &CLAUDE, frame!("claude", "words-before")),
        ("oe-end", &CLAUDE, frame!("claude", "words-after")),
        ("oe-cxfront", &CODEX, frame!("codex", "words-before")),
    ] {
        let _ = stops(tag, scene, drawn);
    }
}

/// Both clients draw the emoji of a keycap as it was pasted. So a text that holds one is compared like
/// any other, and the words of a person beside it stop the Enter.
#[test]
fn words_beside_a_text_with_a_keycap_get_no_enter() {
    for scene in [
        scene!("claude", "keycap-words", WIDE, "keycap", "clear", "clear"),
        scene!("codex", "keycap-words", WIDE, "keycap", "clear", "clear"),
    ] {
        let _ = stops(scene.name, &scene, scene.pasted);
    }
}

/// The chip of another paste is not ae's, however alike it looks.
#[test]
fn a_chip_of_another_count_gets_no_enter() {
    let other = CLAUDE_LONG.pasted.replace("+30 lines", "+29 lines");
    assert_ne!(other, CLAUDE_LONG.pasted, "setup: another count");
    let _ = stops("oe-count", &CLAUDE_LONG, &other);
    let _ = stops("oe-cxcount", &CODEX_LONG, frame!("codex", "person-chip"));
}

/// The noun is no wildcard for the count. A person's paste of two lines is not ae's of many, and the
/// other way round.
#[test]
fn a_chip_with_the_other_noun_and_another_count_gets_no_enter() {
    let _ = stops("oe-one-line", &CLAUDE_LONG, CLAUDE_SINGLE.pasted);
    let _ = stops("oe-many-lines", &CLAUDE_SINGLE, CLAUDE_LONG.pasted);
}

#[test]
fn the_rows_of_the_paste_in_another_order_get_no_enter() {
    for (tag, scene) in [("oe-order", &CLAUDE_ROWS), ("oe-cxorder", &CODEX_ROWS)] {
        let drawn = swapped(scene.pasted, "footer rows below", "so that the cause");
        let _ = stops(tag, scene, &drawn);
    }
}

// ---- the stop is a status of its own, end to end --------------------------------------------------

/// What tells one journal class from another: its action, the marks in front of its summary and the
/// names of its fields. Never a word of the message, a time or an address.
fn class(rig: &Rig) -> (String, String, BTreeSet<String>) {
    let events = rig.events();
    let rows: Vec<_> = events.lines().collect();
    assert_eq!(rows.len(), 1, "one row for one message: {events}");
    let row = json::parse(rows[0]).unwrap_or_else(|why| panic!("{why:?}: {events}"));
    let mut marks = String::new();
    let mut rest = row.get_str("summary").unwrap_or_default();
    while let Some((mark, more)) = rest
        .strip_prefix('[')
        .and_then(|open| open.split_once("] "))
    {
        marks.push_str(mark);
        marks.push(' ');
        rest = more;
    }
    let action = row.get_str("action").unwrap_or_default().to_owned();
    let Value::Obj(fields) = row else {
        panic!("a journal row is an object: {events}");
    };
    (
        action,
        marks,
        fields.into_iter().map(|(name, _)| name).collect(),
    )
}

#[test]
fn a_stop_before_the_enter_has_a_journal_class_of_its_own() {
    let (held, _) = stops("oe-class", &QUESTION, QUESTION.pasted);

    let sent = seat("oe-class-sent", &CLAUDE);
    let said = send(
        &sent,
        &CLAUDE,
        &[("paste", CLAUDE.pasted), ("enter-1", CLAUDE.after)],
    );
    told_sent(&sent, &said);

    let open = seat("oe-class-open", &STASH);
    let words = typed(STASH.clear, "my own unfinished words");
    let _ = send(
        &open,
        &STASH,
        &[("paste", STASH.pasted), ("enter-1", &words)],
    );

    let busy = seat("oe-class-busy", &CLAUDE);
    redraw(&busy, &words);
    let (code, _, stderr) = through(
        &busy,
        (ae::cli::SEND, &["tui", CLAUDE.body()]),
        &[],
        &[DEFER],
    );
    assert_eq!(code, Some(1), "setup: refused before the paste: {stderr}");

    let known = [class(&sent), class(&open), class(&busy)];
    let own = class(&held);
    assert!(
        !known.contains(&own),
        "neither sent, nor unconfirmed, nor abandoned: {own:?} {known:?}"
    );
    assert!(
        held.events().contains("\"body_file\":\""),
        "the row names the body: {}",
        held.events()
    );
}

#[test]
fn a_question_and_a_review_stopped_before_the_enter_keep_their_request() {
    for (tag, verb) in [("oe-ask", ae::cli::ASK), ("oe-review", ae::cli::REVIEW)] {
        let rig = seat(tag, &QUESTION);
        let said = through(
            &rig,
            (verb, &["tui", QUESTION.body()]),
            &[("paste", QUESTION.pasted)],
            &[],
        );
        told_held(&rig, &said, QUESTION.body());
        let id = request_id(&said.1, &said.2);
        let request = ae::reply::find(&rig.dir, &id)
            .unwrap_or_else(|| panic!("{tag}: {id} is not on record: {}", rig.events()));
        assert_eq!(request.status, ae::requests::Status::Pending, "{tag}");
    }
}

/// Nothing was submitted, so the request is not answered.
#[test]
fn a_reply_stopped_before_the_enter_leaves_its_request_open() {
    let rig = seat("oe-reply", &QUESTION);
    rig.seed_human_request();
    let said = through(
        &rig,
        (ae::cli::REPLY, &[HUMAN_REQUEST, QUESTION.body()]),
        &[("paste", QUESTION.pasted)],
        &[],
    );
    told_held(&rig, &said, QUESTION.body());
    let request = ae::reply::find(&rig.dir, HUMAN_REQUEST).expect("the request");
    assert_eq!(
        request.status,
        ae::requests::Status::Pending,
        "{}",
        rig.events()
    );
}

/// The watchdog repeats a notice that carries this line, and a repeat would paste it twice.
#[test]
fn a_stop_before_the_enter_is_never_offered_for_an_automatic_paste() {
    for action in ["quota-advisory", "dead-notice"] {
        let rig = seat(&format!("oe-r-{action}"), &QUESTION);
        let (_, stdout, stderr) = through(
            &rig,
            (ae::cli::SEND, &["tui", QUESTION.body()]),
            &[("paste", QUESTION.pasted)],
            &[("_AE_EVENT_ACTION", action)],
        );
        assert_eq!(reached(&rig), "P", "{action}: {stderr}");
        assert!(
            !stdout.contains("ae-send: retryable-before-submit"),
            "{action}: {stdout}"
        );
    }
}

/// The watchdog owes an idle seat a notice of its new goal, and tries again in a later cycle while
/// the notice counts as not told. A stop before the Enter ends that: the text was pasted once, and
/// nothing pastes it again, also not into a box the person has cleared.
#[test]
fn a_notice_stopped_before_the_enter_is_never_pasted_by_a_later_cycle() {
    let idle = Scene {
        size: ["167", "40"],
        clear: include_str!("../../fixtures/harness-state/claude-idle-167x40.txt"),
        ..CLAUDE
    };
    let rig = seat("oe-notice", &idle);
    let goal = r#"{"ts":"2026-10-07T00:00:00Z","actor":"human","action":"goal","summary":"goal"}"#;
    assert!(
        ae::store::open(&rig.dir)
            .append_event(&format!("{goal}\n"))
            .is_ok(),
        "setup: a goal the seat was not told"
    );
    let cycle = |steps: &[Step<'_>]| {
        through(
            &rig,
            (ae::cli::SEND, &["tui", "a notice is due"]),
            steps,
            &[("_AE_EVENT_ACTION", ae::session_notice::TRIGGER_ACTION)],
        )
    };
    let (_, _, stderr) = cycle(&[("paste", frame!("claude", "words-before"))]);
    assert_eq!(reached(&rig), "P", "one paste and no key: {stderr}");

    redraw(&rig, idle.clear);
    let (_, _, stderr) = cycle(&[]);
    assert_eq!(reached(&rig), "P", "{stderr} {}", rig.events());
}

/// The chat says that no Enter was pressed, and does not paste the line again by itself, also not
/// into a box the person has cleared. The next line is the proof: once it waits behind the first or
/// has reached the pane, the chat has been through its queue again.
#[test]
fn the_chat_tells_a_stop_before_the_enter_and_never_repeats_the_paste() {
    let writer = Writer::with_tool(seat("oe-chat", &CLAUDE));
    let path = writer.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("setup: meta");
    let claude = meta.replacen("agent_bin.main=codex", "agent_bin.main=claude", 1);
    assert_ne!(claude, meta, "setup: the lead is a Claude seat");
    ae::store::publish_private(&path, claude.as_bytes()).expect("setup: the lead's tool");
    let pane = writer.console(true);

    writer.tool.arm_frame("onpaste", QUESTION.pasted);
    writer.raw(&pane, "@lead first canary");
    writer.key(&pane, "Enter");
    writer.wait(&pane, "the chat tells the stop", |screen| {
        let said = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        said.contains("ae pressed no Enter")
    });
    assert_eq!(reached(&writer.tool), "P", "{}", writer.tool.events());

    redraw(&writer.tool, CLAUDE.clear);
    writer.raw(&pane, "@lead second canary");
    writer.key(&pane, "Enter");
    writer.wait(&pane, "the chat went on to the second line", |screen| {
        screen.contains("queued (1 ahead")
            || String::from_utf8_lossy(&writer.tool.wire()).contains("second canary")
    });
    let wire = String::from_utf8_lossy(&writer.tool.wire()).into_owned();
    assert_eq!(wire.matches("first canary").count(), 1, "{wire:?}");
}

// ---- a second attempt -----------------------------------------------------------------------------

/// The closed panel leaves the paste in Claude's box, and the open search keeps it in its own field
/// below an empty box. While it stands there, a second send gives the client nothing. Once the
/// person has taken it away, the send goes through.
#[test]
fn a_second_send_never_pastes_beside_a_paste_that_still_stands() {
    let own = "❯\u{a0}⟦ae:msg from tui⟧\n  own paste canary";
    let emptied = QUESTION.after.replace(own, "❯\u{a0}");
    assert_ne!(emptied, QUESTION.after, "setup: the person cleared the box");
    for (tag, scene, left, cleared, landed) in [
        (
            "oe-2-claude",
            &QUESTION,
            QUESTION.after,
            emptied.as_str(),
            QUESTION.after,
        ),
        (
            "oe-2-codex",
            &SEARCH,
            SEARCH.pasted,
            SEARCH.after,
            CODEX.pasted,
        ),
    ] {
        let (rig, _) = stops(tag, scene, scene.pasted);
        redraw(&rig, left);
        let (code, _, stderr) =
            through(&rig, (ae::cli::SEND, &["tui", scene.body()]), &[], &[DEFER]);
        assert_eq!(
            reached(&rig),
            "P",
            "{tag}: the first paste still stands: {stderr}"
        );
        assert!(code.is_some_and(|code| code != 0), "{tag}: {stderr}");

        redraw(&rig, cleared);
        let said = send(&rig, scene, &[("paste", landed), ("enter-1", cleared)]);
        assert_eq!(reached(&rig), "PPE", "{tag}: {}", said.2);
        told_sent(&rig, &said);
    }
}

// ---- after an Enter: a retry is for the own paste alone -------------------------------------------

/// Claude shows the message as a turn and puts the person's draft back into the box. The message is
/// out, and the draft is not ae's to send.
#[test]
fn a_restored_stash_gets_no_enter_and_the_visible_turn_counts_as_sent() {
    for scene in [&STASH, &STASH_BUSY] {
        let rig = seat(scene.name, scene);
        let said = send(
            &rig,
            scene,
            &[("paste", scene.pasted), ("enter-1", scene.after)],
        );
        assert_eq!(reached(&rig), "PE", "{}: {}", scene.name, said.2);
        told_sent(&rig, &said);
    }
}

/// The turn of a question or a review has blank rows, indents and wrapped rows. It proves the send
/// like a short one: in Claude beside a draft that came back, in Codex beside words a person typed.
#[test]
fn a_visible_turn_of_many_rows_counts_as_sent() {
    for scene in [
        scene!(
            "claude",
            "stash-ask",
            WIDE,
            "ask",
            "stash-ask-clear",
            "stash-ask-after"
        ),
        scene!(
            "claude",
            "stash-request",
            WIDE,
            "request",
            "stash-request-clear",
            "stash-request-after"
        ),
        scene!(
            "codex",
            "typed-ask",
            WIDE,
            "ask",
            "typed-ask-clear",
            "typed-ask-after"
        ),
        scene!(
            "codex",
            "typed-request",
            WIDE,
            "request",
            "typed-request-clear",
            "typed-request-after"
        ),
    ] {
        lands(&scene);
    }
}

/// Both clients draw a turn as Markdown: a code span and bold words lose their marks. The words still
/// are those of the message.
#[test]
fn a_visible_turn_without_its_markdown_marks_counts_as_sent() {
    for scene in [
        scene!(
            "claude",
            "stash-code",
            WIDE,
            "code",
            "stash-code-clear",
            "stash-code-after"
        ),
        scene!(
            "codex",
            "typed-code",
            WIDE,
            "code",
            "typed-code-clear",
            "typed-code-after"
        ),
    ] {
        lands(&scene);
    }
}

/// Other words stand in the box after an Enter and no new turn shows: no further key, and ae claims
/// nothing. An equal message higher up in the transcript was there before and proves nothing. Every
/// retry looks anew.
#[test]
fn other_words_after_an_enter_get_no_enter_and_leave_the_send_unconfirmed() {
    let words = "my own unfinished words";
    // The older message stands above the box in every frame, also while the paste is in it.
    let older = typed(CLAUDE.clear, "⟦ae:msg from tui⟧\n  own paste canary");
    for (tag, scene, pasted, enter, keys) in [
        ("oe-other", &STASH, STASH.pasted, "enter-1", "PE"),
        ("oe-older", &CLAUDE, older.as_str(), "enter-1", "PE"),
        // This client never draws the paste. The first Enter goes out on an empty box.
        ("oe-undrawn", &CLAUDE, CLAUDE.clear, "enter-1", "PE"),
        ("oe-third", &STASH, STASH.pasted, "enter-2", "PEE"),
    ] {
        let rig = seat(tag, scene);
        let other = typed(scene.clear, words);
        let (code, stdout, stderr) = send(&rig, scene, &[("paste", pasted), (enter, &other)]);
        assert_eq!(reached(&rig), keys, "{tag}: {stderr}");
        looked_before_each_enter(&rig, keys.matches('E').count());
        assert_eq!(code, Some(0), "{tag}: {stderr}");
        assert_eq!(
            stdout,
            format!("send to tui (pane {}): outcome: uncertain\n", rig.pane),
            "{tag}: {stderr}"
        );
        assert_eq!(stderr.matches(UNCONFIRMED).count(), 1, "{tag}: {stderr}");
        assert!(
            !stderr.contains("ae pressed no Enter"),
            "{tag}: an Enter went out: {stderr}"
        );
        assert!(
            rig.events().contains("\"summary\":\"[unconfirmed] "),
            "{tag}: {}",
            rig.events()
        );
    }
}

/// Guard: a client that swallowed the Enter still shows the own paste, and gets the second one.
#[test]
fn a_swallowed_enter_is_pressed_again_while_the_own_paste_stands() {
    for (tag, scene) in [
        ("oe-again", &CLAUDE),
        ("oe-cxagain", &CODEX),
        ("oe-chipagain", &CLAUDE_LONG),
    ] {
        let rig = seat(tag, scene);
        let said = send(
            &rig,
            scene,
            &[("paste", scene.pasted), ("enter-2", scene.after)],
        );
        assert_eq!(reached(&rig), "PEE", "{tag}: {}", said.2);
        looked_before_each_enter(&rig, 2);
        told_sent(&rig, &said);
    }
}

/// Guard: a client may draw nothing until the wait is over. The box still reads empty, so nothing
/// foreign is in it, and the Enter goes out.
#[test]
fn a_box_that_stays_empty_gets_its_enter_when_the_wait_is_over() {
    for (tag, scene) in [("oe-empty", &CLAUDE), ("oe-cxempty", &CODEX)] {
        let rig = seat(tag, scene);
        let said = send(&rig, scene, &[("enter-1", scene.after)]);
        assert_eq!(reached(&rig), "PE", "{tag}: {}", said.2);
        told_sent(&rig, &said);
    }
}

/// Guard: the client swallowed that Enter and draws the paste only now. The own paste stands in the
/// box, so it is pressed again. An older message with the same words does not prove that it went out.
#[test]
fn a_paste_drawn_after_the_first_enter_is_pressed_again() {
    let own = "⟦ae:msg from tui⟧\n  own paste canary";
    let (older, first) = (typed(CLAUDE.clear, own), typed(STASH.clear, own));
    for (tag, scene, clear, filled) in [
        ("oe-dueold", CLAUDE, CLAUDE.clear, older.as_str()),
        ("oe-duenew", CLAUDE, STASH.clear, first.as_str()),
        ("oe-cxdue", CODEX, SEARCH.after, CODEX.pasted),
    ] {
        let scene = Scene { clear, ..scene };
        let rig = seat(tag, &scene);
        let steps = [("enter-1", filled), ("enter-2", scene.after)];
        let said = send(&rig, &scene, &steps);
        assert_eq!(reached(&rig), "PEE", "{tag}: {}", said.2);
        looked_before_each_enter(&rig, 2);
        told_sent(&rig, &said);
    }
}

/// An older message of ae comes into view only together with this paste. ae did not paste it in this
/// send, so it is no part of the own paste.
#[test]
fn an_older_message_that_appears_with_the_paste_gets_no_enter() {
    let both = "⟦ae:msg from lead⟧ an older note⟦ae:msg from tui⟧\n  own paste canary";
    let _ = stops("oe-both", &CLAUDE, &typed(CLAUDE.clear, both));
}

/// `frame`, Claude's recorded scrolled box, with the words of a person in every row it shows.
fn own_draft(frame: &str) -> String {
    let mut boxed = false;
    let rows: Vec<_> = frame
        .split('\n')
        .map(|row| {
            if row.contains('─') {
                boxed = row.contains('↑');
            } else if boxed {
                return "  my own unfinished words";
            }
            row
        })
        .collect();
    let drawn = rows.join("\n");
    assert!(
        drawn.contains("my own unfinished words") && !drawn.contains("with the numbers"),
        "setup: the draft stands in place of the paste"
    );
    drawn
}

/// Claude puts a tall draft of a person back into the box after the Enter, and the box scrolls. A
/// text with marks, which a client may compose in another way, never makes that draft ae's own.
#[test]
fn a_scrolled_draft_after_an_enter_gets_no_enter_for_a_text_with_accents() {
    let scene = scene!("claude", "accents", WIDE, "accents", "clear", "clear");
    let draft = own_draft(frame!("claude", "tall"));
    let rig = seat("oe-scrolled", &scene);
    let steps = [
        ("paste", scene.pasted),
        ("enter-1", draft.as_str()),
        ("enter-2", scene.after),
    ];
    let (code, stdout, stderr) = send(&rig, &scene, &steps);
    let trace = trace(&rig);
    assert!(
        trace.iter().any(|row| row == "drawn enter-1"),
        "setup: the draft was drawn: {trace:?}"
    );
    assert_eq!(reached(&rig), "PE", "{stderr}");
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane),
        "{stderr}"
    );
    assert_eq!(stderr.matches(UNCONFIRMED).count(), 1, "{stderr}");
    assert!(
        rig.events().contains("\"summary\":\"[unconfirmed] "),
        "{}",
        rig.events()
    );
}

/// Guard: a scrolled box that shows a part of the own paste exactly still gets its second Enter, also
/// for a text with a mark in a row the box hides.
#[test]
fn a_swallowed_enter_is_pressed_again_on_a_scrolled_paste_of_a_text_with_accents() {
    let tall = scene!("claude", "tall", SMALL, "tall", "tall-clear", "tall-after");
    let body = tall.body().replace("please review", "please re\u{301}view");
    assert_ne!(body, tall.body(), "setup: a mark in a hidden row");
    let rig = seat("oe-tallmarks", &tall);
    let steps = [("paste", tall.pasted), ("enter-2", tall.after)];
    let said = through(&rig, (ae::cli::SEND, &["tui", &body]), &steps, &[]);
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    assert!(wire.contains("re\u{301}view"), "setup: the mark was pasted");
    assert_eq!(reached(&rig), "PEE", "{}", said.2);
    looked_before_each_enter(&rig, 2);
    told_sent(&rig, &said);
}

// ---- a chip that stood there before ---------------------------------------------------------------

/// A paste of a person stands folded and alone in the box. It counts as text like any other.
#[test]
fn a_chip_a_person_left_in_the_box_gets_no_enter_and_no_paste() {
    let rig = seat("oe-chip", &CODEX);
    redraw(&rig, frame!("codex", "person-chip"));
    let (code, _, stderr) = through(&rig, (ae::cli::SEND, &["tui", CODEX.body()]), &[], &[DEFER]);
    assert_eq!(reached(&rig), "", "nothing reached the pane: {stderr}");
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("composer occupied") && stderr.contains("Nothing pasted."),
        "{stderr}"
    );
}

/// The client kept ae's own folded paste through every Enter of its send. The next send neither
/// presses Enter on it nor pastes beside it.
#[test]
fn a_chip_an_earlier_send_left_gets_no_enter_from_the_next_one() {
    let rig = seat("oe-old-chip", &CODEX_LONG);
    let (_, _, first) = send(&rig, &CODEX_LONG, &[("paste", CODEX_LONG.pasted)]);
    let before = reached(&rig);
    assert!(before.starts_with("PE"), "setup: {before} {first}");

    let (code, _, stderr) = through(
        &rig,
        (ae::cli::SEND, &["tui", CODEX_LONG.body()]),
        &[],
        &[DEFER],
    );
    assert_eq!(reached(&rig), before, "{stderr}");
    assert_eq!(code, Some(1), "{stderr}");
}

// ---- every paste that lands today still lands -----------------------------------------------------

/// One paste, one Enter, and a send that says so.
fn lands(scene: &Scene) {
    let rig = seat(scene.name, scene);
    let said = send(
        &rig,
        scene,
        &[("paste", scene.pasted), ("enter-1", scene.after)],
    );
    assert_eq!(reached(&rig), "PE", "{}: {}", scene.name, said.2);
    told_sent(&rig, &said);
}

macro_rules! lands {
    ($($test:ident: $scene:expr;)+) => {
        $(
            #[test]
            fn $test() {
                lands(&$scene);
            }
        )+
    };
}

lands! {
    lands_claude_plain: CLAUDE;
    lands_claude_wrapped: CLAUDE_ROWS;
    lands_claude_chip: CLAUDE_LONG;
    lands_claude_chip_of_one_line_break: CLAUDE_SINGLE;
    lands_claude_chip_on_two_rows: scene!("claude", "long-narrow", NARROW, "long", "narrow-clear", "narrow-clear");
    lands_claude_wide: scene!("claude", "wide", WIDE, "wide", "clear", "clear");
    lands_claude_emoji: scene!("claude", "emoji", WIDE, "emoji", "clear", "clear");
    lands_claude_rtl: scene!("claude", "rtl", WIDE, "rtl", "clear", "clear");
    lands_claude_slash: scene!("claude", "slash", WIDE, "slash", "clear", "clear");
    lands_claude_clipped: scene!("claude", "tall", SMALL, "tall", "tall-clear", "tall-after");
    lands_claude_busy: scene!("claude", "busy", WIDE, "plain", "busy-clear", "busy-after");
    lands_claude_compacting: scene!("claude", "compact", WIDE, "plain", "compact-clear", "compact-after");
    lands_codex_plain: CODEX;
    lands_codex_wrapped: CODEX_ROWS;
    lands_codex_chip: CODEX_LONG;
    lands_codex_chip_on_two_rows: scene!("codex", "long-narrow", NARROW, "long", "narrow-clear", "narrow-clear");
    lands_codex_wide: scene!("codex", "wide", WIDE, "wide", "clear", "clear");
    lands_codex_emoji: scene!("codex", "emoji", WIDE, "emoji", "clear", "clear");
    lands_codex_rtl: scene!("codex", "rtl", WIDE, "rtl", "clear", "clear");
    lands_codex_slash: scene!("codex", "slash", WIDE, "slash", "clear", "clear");
    lands_codex_tall: scene!("codex", "tall", SMALL, "tall", "tall-clear", "tall-after");
    lands_codex_busy: scene!("codex", "busy", WIDE, "plain", "busy-clear", "busy-after");
    lands_codex_compacting: scene!("codex", "compact", WIDE, "plain", "compact-clear", "compact-after");
}

macro_rules! shapes {
    ($tool:literal, $size:expr, $clear:literal: $($name:literal $payload:literal,)+) => {
        [$(scene!($tool, $name, $size, $payload, $clear, $clear)),+]
    };
}

/// Every text of the table in one seat, in turn: one paste, one Enter, and a send that says so. The
/// box is empty again before the next one. Each text that fails is named.
fn every_shape_lands(tag: &str, shapes: &[Scene]) {
    let rig = seat(tag, &shapes[0]);
    let mut wrong = Vec::new();
    for scene in shapes {
        redraw(&rig, scene.clear);
        let before = reached(&rig).len();
        let (code, stdout, stderr) = send(
            &rig,
            scene,
            &[("paste", scene.pasted), ("enter-1", scene.after)],
        );
        let keys = reached(&rig)[before..].to_owned();
        if keys != "PE" || code != Some(0) || !stdout.ends_with("outcome: sent\n") {
            wrong.push(format!("{}: {keys} {code:?} {stderr}", scene.name));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} texts do not land: {wrong:#?}",
        wrong.len(),
        shapes.len()
    );
}

// A client draws a text in its own way: an indent, a tab as blanks, blanks at a wrap, no cell for
// some characters, another form of a letter. Codex scrolls a tall text and marks the first row it
// shows. The drawn characters and their order are those of the paste all the same.

#[test]
fn lands_every_shape_in_claude() {
    let shapes = shapes!("claude", WIDE, "clear":
        "indent" "indent",
        "request" "request",
        "tab" "tab",
        "tabline" "tabline",
        "accents" "accents",
        "hindi" "hindi",
        "thai" "thai",
        "flags" "flags",
        "columns" "columns",
        "words" "words",
        "table" "table",
        "keycap" "keycap",
        "kana" "kana",
        "hangul" "hangul",
        "ohm" "ohm",
        "arabic" "arabic",
        "polytonic" "polytonic",
        "compat" "compat",
    );
    every_shape_lands("oe-shapes", &shapes);
}

#[test]
fn lands_every_shape_in_a_small_claude() {
    let shapes = shapes!("claude", SMALL, "tall-clear":
        "indent-small" "indent",
        "columns-small" "columns",
    );
    every_shape_lands("oe-small", &shapes);
}

#[test]
fn lands_every_shape_in_codex() {
    let shapes = shapes!("codex", WIDE, "clear":
        "indent" "indent",
        "list" "list",
        "request" "request",
        "ask" "ask",
        "rows" "rows",
        "tab" "tab",
        "tabline" "tabline",
        "unseen" "unseen",
        "accents" "accents",
        "hindi" "hindi",
        "thai" "thai",
        "flags" "flags",
        "columns" "columns",
        "words" "words",
        "table" "table",
        "keycap" "keycap",
        "bengali" "bengali",
        "tamil" "tamil",
        "telugu" "telugu",
        "gujarati" "gujarati",
        "kannada" "kannada",
        "malayalam" "malayalam",
        "punjabi" "punjabi",
        "sinhala" "sinhala",
        "burmese" "burmese",
        "khmer" "khmer",
        "tibetan" "tibetan",
        "javanese" "javanese",
    );
    every_shape_lands("oe-cxshapes", &shapes);
}

#[test]
fn lands_every_shape_in_a_small_codex() {
    let shapes = shapes!("codex", SMALL, "tall-clear":
        "indent-small" "indent",
        "list-small" "list",
        "request-small" "request",
        "ask-small" "ask",
        "rows-small" "rows",
        "columns-small" "columns",
    );
    every_shape_lands("oe-cxsmall", &shapes);
}

/// The lines of a log hold control characters. A newer tmux prints them in another form on the way to
/// the client, so the exact bytes are read where ae hands them to tmux. The line of ae and the words
/// around those characters reach the client as they are.
#[test]
fn lands_control_characters() {
    for scene in [
        scene!("claude", "ansi", WIDE, "ansi", "clear", "clear"),
        scene!("codex", "ansi", WIDE, "ansi", "clear", "clear"),
    ] {
        let rig = seat(scene.name, &scene);
        let steps = [("paste", scene.pasted), ("enter-1", scene.after)];
        let said = through(&rig, (ae::cli::SEND, &["tui", scene.body()]), &steps, &[]);
        assert_eq!(reached(&rig), "PE", "{}: {}", scene.name, said.2);
        told_sent(&rig, &said);
        let handed =
            fs::read(rig.scratch.join("oe.trace.loaded")).expect("setup: the loaded bytes");
        assert_eq!(
            String::from_utf8(handed).as_deref(),
            Ok(scene.payload),
            "{}",
            scene.name
        );
        let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
        for framed in [
            "\u{1b}[200~⟦ae:msg from tui⟧\rthe log says ",
            "and then stops\u{1b}[201~",
        ] {
            assert!(wire.contains(framed), "{}: {wire:?}", scene.name);
        }
    }
}

/// Guard: Claude takes the characters that draw nothing out of the text at the first Enter, keeps
/// the rest in the box and asks for a second Enter. The rest still is ae's own paste.
#[test]
fn lands_claude_unseen() {
    let scene = scene!("claude", "unseen", WIDE, "unseen", "clear", "clear");
    let rig = seat(scene.name, &scene);
    let steps = [
        ("paste", scene.pasted),
        ("enter-1", frame!("claude", "unseen-removed")),
        ("enter-2", scene.after),
    ];
    let said = send(&rig, &scene, &steps);
    assert_eq!(reached(&rig), "PEE", "{}", said.2);
    told_sent(&rig, &said);
}

/// Guard: Muse folds a long paste into a chip whose form ae has not measured for a proof. An
/// ordinary message lands there today.
#[test]
fn lands_muse_chip() {
    let rig = Rig::with_mode("oe-muse", "muse", 0, "chipfold");
    let said = rig.run_said(ae::cli::SEND, &["tui", CLAUDE_LONG.body()], &[]);
    told_sent(&rig, &said);
    assert_eq!(rig.submitted(), CLAUDE_LONG.payload, "{}", said.2);
    assert_eq!(rig.enter_count(), 1, "{}", said.2);
}

/// Guard: an interrupt keeps its path for now, its Enter beside the words of a person included.
#[test]
fn an_interrupt_beside_the_words_of_a_person_keeps_its_enter() {
    let rig = seat("oe-interrupt", &CLAUDE);
    let (code, _, stderr) = through(
        &rig,
        (ae::cli::INTERRUPT, &["tui", CLAUDE.body()]),
        &[
            ("paste", frame!("claude", "words-before")),
            ("enter-1", CLAUDE.after),
        ],
        &[],
    );
    assert_eq!(reached(&rig), "XPE", "{stderr}");
    assert_eq!(code, Some(0), "{stderr}");
}

// ---- the wait for the own paste -------------------------------------------------------------------

/// The Enter comes after `when` was drawn, not before, and the send lands.
fn waits_for(rig: &Rig, scene: &Scene, when: &str, steps: &[Step<'_>]) {
    let said = send(rig, scene, steps);
    let trace = trace(rig);
    let at = |row: &str| trace.iter().position(|said| said == row);
    let (drawn, pressed) = (at(&format!("drawn {when}")), at("enter"));
    assert!(
        drawn.is_some() && drawn < pressed,
        "the Enter waits for the paste: {trace:?} {}",
        said.2
    );
    assert_eq!(reached(rig), "PE", "{trace:?} {}", said.2);
    told_sent(rig, &said);
}

/// Codex was measured to draw a paste up to 1.6 seconds late. Until then its box is empty.
#[test]
fn a_paste_that_is_drawn_late_is_waited_for() {
    for (tag, scene, when) in [
        ("oe-late", &CODEX, "late-1600"),
        ("oe-cllate", &CLAUDE, "read-3"),
    ] {
        let rig = seat(tag, scene);
        let steps = [(when, scene.pasted), ("enter-1", scene.after)];
        waits_for(&rig, scene, when, &steps);
    }
}

/// A box that lacks its lower rule is still being drawn, also when two reads of it are equal.
#[test]
fn a_box_that_is_half_drawn_is_waited_for() {
    let rig = seat("oe-half", &CLAUDE);
    let drawing = half(CLAUDE.pasted);
    let steps = [
        ("paste", drawing.as_str()),
        ("read-4", CLAUDE.pasted),
        ("enter-1", CLAUDE.after),
    ];
    waits_for(&rig, &CLAUDE, "read-4", &steps);
}

/// Guard: Codex draws no rule that could be missing. Its first row alone is a part of the paste, so
/// an Enter may follow at once or after the wait, and the send lands either way.
#[test]
fn lands_codex_half_drawn() {
    let rig = seat("oe-cxhalf", &CODEX);
    let drawing = half(CODEX.pasted);
    let steps = [
        ("paste", drawing.as_str()),
        ("read-4", CODEX.pasted),
        ("enter-1", CODEX.after),
    ];
    let said = send(&rig, &CODEX, &steps);
    assert_eq!(reached(&rig), "PE", "{}", said.2);
    told_sent(&rig, &said);
}

/// The screen reads of one plain send, counted with release 2026.12.134, whose way to the Enter is
/// that of `59d56f319`.
const READS: usize = 4;

/// Guard: the look at the box costs a plain send at most one read of the screen.
#[test]
fn a_plain_send_costs_at_most_one_screen_read_more() {
    for (tag, scene) in [("oe-reads", &CLAUDE), ("oe-cxreads", &CODEX)] {
        let rig = seat(tag, scene);
        let said = send(
            &rig,
            scene,
            &[("paste", scene.pasted), ("enter-1", scene.after)],
        );
        told_sent(&rig, &said);
        let trace = trace(&rig);
        let reads = trace.iter().filter(|row| *row == "read").count();
        assert!(reads <= READS + 1, "{tag}: {reads} reads: {trace:?}");
    }
}

// ---- the same words in another spelling, and nothing else -----------------------------------------

/// Claude composes the accents of this payload, so its box never fits the text exactly.
const ACCENTS: Scene = scene!("claude", "accents", WIDE, "accents", "clear", "clear");
/// Codex leaves dim letters of its placeholder, each in its own column, beside the signs of Hindi.
const HINDI: Scene = scene!("codex", "hindi", WIDE, "hindi", "clear", "clear");

/// A pane of 17 rows, where both clients scroll a tall box.
const SHORT: [&str; 2] = ["120", "17"];
/// One pane of a lead pair in an 80x24 window.
const PHONE: [&str; 2] = ["39", "23"];

macro_rules! frame_143 {
    ($($part:literal),+) => {
        include_str!(concat!("../../fixtures/own-enter/143/", $($part),+, ".esc"))
    };
}

/// A recording of 29 December 2026: the same clients, with the pane size in the clear frame.
macro_rules! recorded {
    ($tool:literal, $name:literal, $size:expr, $payload:literal, $clear:literal) => {
        Scene {
            name: concat!($tool, "-", $name),
            tool: $tool,
            size: $size,
            payload: include_str!(concat!("../../fixtures/own-enter/143/", $payload, ".txt")),
            clear: frame_143!($tool, "-clear-", $clear),
            pasted: frame_143!($tool, "-", $name),
            after: frame_143!($tool, "-clear-", $clear),
        }
    };
}

/// A scrolled box of a decomposed text, which Claude paints composed.
const TALL_NFD: Scene = recorded!("claude", "tall-nfd", SHORT, "tall-nfd", "120x17");
const TALL_NFD_39: Scene = recorded!("claude", "tall-nfd-39", PHONE, "tall-nfd", "39x23");

/// `frame` with its first `from` turned into `to`.
fn edited(frame: &str, from: &str, to: &str) -> String {
    let drawn = frame.replacen(from, to, 1);
    assert_ne!(drawn, frame, "setup: {from:?} stands in the frame");
    drawn
}

/// An open end: `keys` reached the client, the step `when` was drawn, and ae said once that it
/// could not confirm.
fn told_open(rig: &Rig, (code, stdout, stderr): &Said, keys: &str, when: &str) {
    assert_eq!(reached(rig), keys, "{stderr}");
    let trace = trace(rig);
    let drawn = format!("drawn {when}");
    assert!(trace.contains(&drawn), "setup: {drawn}: {trace:?}");
    assert_eq!(*code, Some(0), "{stderr}");
    assert_eq!(
        *stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane),
        "{stderr}"
    );
    assert_eq!(stderr.matches(UNCONFIRMED).count(), 1, "{stderr}");
}

/// The recorded redraw of [`ACCENTS`] with `words` in place of its body; ae's first line stays.
fn under_own_line(words: &str) -> String {
    assert!(ACCENTS.body().contains('\u{308}'), "setup: decomposed");
    edited(
        ACCENTS.pasted,
        "Pr\u{fc}fung der \u{dc}bergabe, bitte \u{e4}ndern",
        words,
    )
}

#[test]
fn another_word_under_the_own_first_line_gets_no_enter_for_a_text_with_accents() {
    let draft = under_own_line("Pr\u{fc}fung der \u{dc}bergabe, bitte l\u{f6}schen");
    let _ = stops("oe-143-word", &ACCENTS, &draft);
}

/// The client swallows an Enter and gets the next one for its redraw of the paste. A person's
/// text of another shape under the same first line gets none.
#[test]
fn a_retry_takes_the_redrawn_paste_and_never_a_draft_under_the_own_first_line() {
    // One blank row less above the box, so the taller box moves nothing else.
    let draft = under_own_line("my own unfinished words\n  and a second row");
    let draft = draft.replacen("\n\n", "\n", 1);
    let rig = seat("oe-143-retry", &ACCENTS);
    let steps = [("paste", ACCENTS.pasted), ("enter-2", draft.as_str())];
    let said = send(&rig, &ACCENTS, &steps);
    told_open(&rig, &said, "PEE", "enter-2");
}

/// A mark is a part of a letter. A box without it holds another word, in both clients.
#[test]
fn a_person_who_drops_the_marks_gets_no_enter() {
    let plain = under_own_line("Prufung der Ubergabe, bitte andern");
    let _ = stops("oe-143-plain", &ACCENTS, &plain);
    let codex = scene!("codex", "accents", WIDE, "accents", "clear", "clear");
    let one = edited(codex.pasted, "a\u{308}ndern", "andern");
    let _ = stops("oe-143-cxplain", &codex, &one);
}

/// Only the placeholder's own letter, dim and in its own column, is Codex's leftover. The same
/// letter in the style of typed text is a person's, and so is a dim letter of another column.
#[test]
fn a_letter_that_is_not_the_placeholder_in_its_place_gets_no_enter() {
    let dim = "\u{1b}[2ms\u{1b}[0m";
    for (tag, letter) in [("oe-143-typed", "s"), ("oe-143-dim", "\u{1b}[2mC\u{1b}[0m")] {
        let _ = stops(tag, &HINDI, &edited(HINDI.pasted, dim, letter));
    }
}

#[test]
fn another_hindi_word_under_the_own_first_line_gets_no_enter() {
    let draft = edited(HINDI.pasted, "\u{917}\u{90f}", "\u{925}\u{947}");
    let _ = stops("oe-143-hindi", &HINDI, &draft);
}

// ---- a part of the paste from its start is not the paste ------------------------------------------

/// The complete box of Codex without the last word of the message.
fn prefix() -> String {
    edited(CODEX.pasted, "own paste canary", "own paste")
}

#[test]
fn a_codex_box_that_never_shows_the_last_word_gets_no_enter() {
    let _ = stops("oe-143-prefix", &CODEX, &prefix());
}

#[test]
fn a_codex_box_that_shows_the_last_word_late_is_waited_for() {
    let short = prefix();
    let rig = seat("oe-143-rest", &CODEX);
    let steps = [
        ("paste", short.as_str()),
        ("late-1600", CODEX.pasted),
        ("enter-1", CODEX.after),
    ];
    waits_for(&rig, &CODEX, "late-1600", &steps);
}

#[test]
fn a_codex_box_that_lost_the_last_word_after_the_enter_gets_no_second_one() {
    let short = prefix();
    let rig = seat("oe-143-left", &CODEX);
    let steps = [("paste", CODEX.pasted), ("enter-1", short.as_str())];
    let said = send(&rig, &CODEX, &steps);
    told_open(&rig, &said, "PE", "enter-1");
}

// ---- a scrolled box that Claude painted composed --------------------------------------------------

lands! {
    lands_claude_scrolled_composed: TALL_NFD;
    lands_claude_scrolled_composed_at_39_columns: TALL_NFD_39;
}

#[test]
fn a_swallowed_enter_is_pressed_again_on_a_scrolled_composed_paste() {
    for (tag, scene) in [("oe-143-again", TALL_NFD), ("oe-143-again39", TALL_NFD_39)] {
        let rig = seat(tag, &scene);
        let steps = [("paste", scene.pasted), ("enter-2", scene.after)];
        let said = send(&rig, &scene, &steps);
        assert_eq!(reached(&rig), "PEE", "{}", said.2);
        looked_before_each_enter(&rig, 2);
        told_sent(&rig, &said);
    }
}

/// Guard: a person's word, or one letter without its mark, in the rows that a scrolled box shows.
#[test]
fn a_scrolled_composed_box_with_a_personal_edit_gets_no_enter() {
    for (tag, from, to) in [
        ("oe-143-tallword", "bitte", "danke"),
        ("oe-143-tallmark", "\u{e4}ndern", "andern"),
    ] {
        let _ = stops(tag, &TALL_NFD, &edited(TALL_NFD.pasted, from, to));
    }
}

#[test]
fn a_scrolled_composed_paste_that_a_person_edited_after_the_enter_gets_no_second_one() {
    let draft = edited(TALL_NFD.pasted, "bitte", "danke");
    let rig = seat("oe-143-edited", &TALL_NFD);
    let steps = [("paste", TALL_NFD.pasted), ("enter-1", draft.as_str())];
    let said = send(&rig, &TALL_NFD, &steps);
    told_open(&rig, &said, "PE", "enter-1");
}

// ---- guards: the other recordings of that day still land ------------------------------------------

#[test]
fn lands_the_recorded_claude_pastes() {
    every_shape_lands(
        "oe-143-cl",
        &[recorded!("claude", "ordinary", WIDE, "ordinary", "120x40")],
    );
    every_shape_lands(
        "oe-143-clshort",
        &[recorded!("claude", "tall-mix", SHORT, "tall-mix", "120x17")],
    );
    every_shape_lands(
        "oe-143-cl39",
        &[
            recorded!("claude", "ordinary-39", PHONE, "ordinary", "39x23"),
            recorded!("claude", "faces-39", PHONE, "faces", "39x23"),
            recorded!("claude", "accents-39", PHONE, "accents", "39x23"),
            recorded!("claude", "hindi-39", PHONE, "hindi", "39x23"),
            recorded!("claude", "tall-mix-39", PHONE, "tall-mix", "39x23"),
        ],
    );
}

#[test]
fn lands_the_recorded_codex_pastes() {
    every_shape_lands(
        "oe-143-cx",
        &[recorded!("codex", "ordinary", WIDE, "ordinary", "120x40")],
    );
    every_shape_lands(
        "oe-143-cxshort",
        &[
            recorded!("codex", "rows-mix", SHORT, "rows-mix", "120x17"),
            recorded!("codex", "rows-nfd", SHORT, "rows-nfd", "120x17"),
        ],
    );
    every_shape_lands(
        "oe-143-cx39",
        &[
            recorded!("codex", "ordinary-39", PHONE, "ordinary", "39x23"),
            recorded!("codex", "faces-39", PHONE, "faces", "39x23"),
            recorded!("codex", "accents-39", PHONE, "accents", "39x23"),
            recorded!("codex", "hindi-39", PHONE, "hindi", "39x23"),
            recorded!("codex", "rows-mix-39", PHONE, "rows-mix", "39x23"),
            recorded!("codex", "rows-nfd-39", PHONE, "rows-nfd", "39x23"),
        ],
    );
}

// ---- a box that lost the end of the paste, with only the rows above it scrolled off ----------------

/// `frame` with the last `word` in it turned into `with`. The scroll row and the rules stay.
fn cut_end(frame: &str, word: &str, with: &str) -> String {
    let (head, tail) = frame.rsplit_once(word).expect("setup: the last word");
    format!("{head}{with}{tail}")
}

#[test]
fn a_scrolled_box_without_its_last_word_gets_no_enter() {
    let plain = scene!("claude", "tall", SMALL, "tall", "tall-clear", "tall-after");
    for (tag, scene, word) in [
        ("oe-143-end", TALL_NFD, "caf\u{e9}."),
        ("oe-143-endplain", plain, "numbers"),
    ] {
        let _ = stops(tag, &scene, &cut_end(scene.pasted, word, ""));
    }
}

#[test]
fn a_scrolled_paste_cut_at_its_end_after_the_enter_gets_no_second_one() {
    let draft = cut_end(TALL_NFD.pasted, "caf\u{e9}.", "caf");
    let rig = seat("oe-143-endlate", &TALL_NFD);
    let steps = [("paste", TALL_NFD.pasted), ("enter-1", draft.as_str())];
    let said = send(&rig, &TALL_NFD, &steps);
    told_open(&rig, &said, "PE", "enter-1");
}

/// Guard: blanks and two empty lines end the text, so two empty rows end the box. Built from the
/// recorded tall box.
#[test]
fn a_scrolled_paste_that_ends_in_blanks_and_empty_lines_lands() {
    let tall = scene!("claude", "tall", SMALL, "tall", "tall-clear", "tall-after");
    let cursor = "\u{1b}[7m \u{1b}[0m";
    let mut rows: Vec<&str> = tall.pasted.split('\n').collect();
    let top = rows.iter().position(|row| row.contains('\u{2191}'));
    let top = top.expect("setup: the scroll row") + 1;
    rows.drain(top..top + 2);
    let end = rows.iter().position(|row| row.contains(cursor));
    let end = end.expect("setup: the cursor");
    let (last, empty) = (rows[end].replace(cursor, ""), format!("  {cursor}"));
    rows[end] = &last;
    rows.insert(end + 1, "  ");
    rows.insert(end + 2, &empty);
    let drawn = rows.join("\n");
    let rig = seat("oe-143-blank", &tall);
    let steps = [("paste", drawn.as_str()), ("enter-1", tall.after)];
    let body = format!("{}  \n\n", tall.body());
    let said = through(&rig, (ae::cli::SEND, &["tui", &body]), &steps, &[]);
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    assert!(wire.contains("numbers  \r\r\u{1b}[201~"), "setup: {wire:?}");
    assert_eq!(reached(&rig), "PE", "{}", said.2);
    told_sent(&rig, &said);
}
