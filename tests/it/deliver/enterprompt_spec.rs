//! enterprompt acceptance (issue #224): no ordinary Enter goes into a question
//! that only a human may answer.
//!
//! ae read the screen for such a question before the paste, then pressed Enter
//! without a second look. Here the question is drawn AFTER the paste, or after
//! the first Enter, and no further Enter may follow.
//!
//! The pane is the fake TUI replaying frozen frames of the real tools; its own
//! wire receipt is the witness of every byte ae typed. A tmux shim on the
//! sender's `PATH` makes the timing causal: it returns from `paste-buffer`, or
//! from `send-keys Enter`, only when the pane shows the next frame. The same
//! shim records every screen read and can stop answering them.
//!
//! ae reads the box of Claude and Codex and must see its own paste there, so a
//! stop before the first Enter is a status of its own (`ownenter_spec`). agy has
//! no box model and keeps the unconfirmed end, as an interrupt and a launch do.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files and a private tmux shim, beside the assertions"
)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use ae::deliver::{Request, Shape, deliver, deliver_composed};
use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::tool::Composed;

use super::ownenter_spec::{HELD, request_id};
use super::{HUMAN_REQUEST, Rig, WITNESS_WAIT, await_evidence};

const CLAUDE_CLEAR: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const CLAUDE_TRUST: &str = include_str!("../../fixtures/claude-trust/claude-trust-modal-80x24.txt");
const CODEX_CLEAR: &str = include_str!("../../fixtures/codex-start/codex-ready-0.180.0-80x24.esc");
const CODEX_LOGIN: &str = include_str!("../../fixtures/dialogseat/codex-0.171.0-login-120x40.txt");
const CODEX_TRUST: &str =
    include_str!("../../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.esc");
const AGY_CLEAR: &str = include_str!("../../fixtures/agy-composer/agy-composed-frame-80x24.txt");
const AGY_TRUST: &str = include_str!("../../fixtures/agy-composer/agy-trust-modal-frame.txt");
const OPENCODE_CLEAR: &str =
    include_str!("../../fixtures/opencode-composer/opencode-composed-frame.esc");

/// The codex placeholder in the clear frame, replaced by a staged draft.
const CODEX_PLACEHOLDER: &str = "\x1b[2mAsk Codex to do anything\x1b[0m";

const BODY: &str = "late question canary";
const RETRYABLE: &str = "ae-send: retryable-before-submit";

/// One tool: its clear composer, a question of its own, and a text only the
/// question shows.
#[derive(Clone, Copy)]
struct Seat {
    tool: &'static str,
    clear: &'static str,
    question: &'static str,
    mark: &'static str,
}

const CLAUDE: Seat = Seat {
    tool: "claude",
    clear: CLAUDE_CLEAR,
    question: CLAUDE_TRUST,
    mark: "Quick safety check:",
};
const CODEX_SIGN_IN: Seat = Seat {
    tool: "codex",
    clear: CODEX_CLEAR,
    question: CODEX_LOGIN,
    mark: "Sign in with Device Code",
};
const CODEX_FOLDER: Seat = Seat {
    tool: "codex",
    clear: CODEX_CLEAR,
    question: CODEX_TRUST,
    mark: "Trust this folder?",
};
const AGY: Seat = Seat {
    tool: "agy",
    clear: AGY_CLEAR,
    question: AGY_TRUST,
    mark: "Do you trust",
};

/// A frame's printable rows, its colour sequences dropped.
fn plain(screen: &str) -> String {
    let mut out = String::new();
    let mut chars = screen.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            let _ = chars.by_ref().find(char::is_ascii_alphabetic);
        } else {
            out.push(ch);
        }
    }
    out
}

/// A rig on `seat`'s clear frame, after proving that the detector as it stands
/// names the question and not the clear frame.
fn rig_on(tag: &str, seat: Seat) -> Rig {
    assert!(
        ae::watchdog::human_prompt_class(&plain(seat.question), seat.tool).is_some(),
        "setup: the detector names this question: {}",
        seat.tool
    );
    assert!(
        ae::watchdog::human_prompt_class(&plain(seat.clear), seat.tool).is_none(),
        "setup: the clear frame shows no question: {}",
        seat.tool
    );
    Rig::with_frame(tag, seat.tool, seat.clear)
}

const SHIM: &str = r#"#!/usr/bin/perl
use strict; use warnings;
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    my $opt = $ARGV[$i++];
    ++$i if $opt eq '-S' || $opt eq '-L' || $opt eq '-f';
}
my @global = @ARGV[0 .. $i - 1];
my $cmd = $ARGV[$i] // '';
sub note {
    open my $f, '>>', $ENV{EP_TRACE} or die "setup: trace: $!";
    print $f "$_[0]\n" or die "setup: trace write: $!";
    close $f or die "setup: trace close: $!";
}
my $event = $cmd eq 'paste-buffer' ? 'paste'
    : $cmd eq 'send-keys' && $ARGV[-1] eq 'Enter' ? 'enter' : '';
if ($cmd eq 'capture-pane' && -e $ENV{EP_BLIND}) { note('blind'); exit 1; }
note($event ne '' ? $event : $cmd);
if ($event eq '') { exec { $ENV{EP_TMUX} } $ENV{EP_TMUX}, @ARGV; die "setup: exec: $!"; }
my ($pane) = map { $ARGV[$_ + 1] } grep { $ARGV[$_] eq '-t' } 0 .. $#ARGV - 1;
system { $ENV{EP_TMUX} } $ENV{EP_TMUX}, @ARGV;
exit 1 if $?;
my ($mark, $next) = ($ENV{EP_AWAIT}, 0);
if ($event eq 'enter' && defined $ENV{EP_NEXT}) {
    if (-e $ENV{EP_NEXT}) { $next = 1; } else { $mark = $ENV{EP_THEN}; }
}
if (($ENV{EP_AWAIT_ON} // '') eq $event) {
    my $seen = 0;
    for (1 .. 1200) {
        open my $read, '-|', $ENV{EP_TMUX}, @global, 'capture-pane', '-p', '-t', $pane
            or die "setup: await: $!";
        my $screen = do { local $/; <$read> } // '';
        close $read;
        if (index($screen, $mark) >= 0) { $seen = 1; last; }
        select(undef, undef, undef, 0.05);
    }
    note($seen ? 'awaited' : 'await-timeout');
}
if ($next) { rename $ENV{EP_NEXT}, $ENV{EP_ONENTER} or die "setup: next frame: $!"; }
if (($ENV{EP_BLIND_ON} // '') eq $event) {
    open my $f, '>', $ENV{EP_BLIND} or die "setup: blind: $!";
    close $f;
}
exit 0;
"#;

/// The environment that puts the shim before tmux, armed with `arms`.
fn shim(rig: &Rig, arms: &[(&str, &str)]) -> Vec<(String, String)> {
    let inherited = std::env::var_os("PATH").expect("setup: PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("setup: a real tmux");
    let bin = rig.scratch.join("ep-bin");
    std::fs::create_dir_all(&bin).expect("setup: shim directory");
    let path = bin.join("tmux");
    std::fs::write(&path, SHIM).expect("setup: shim");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("setup: executable shim");
    crate::warm::script(&path);
    let own = |key: &str, value: String| (key.to_owned(), value);
    let mut envs = vec![
        own(
            "PATH",
            format!("{}:{}", bin.display(), inherited.to_string_lossy()),
        ),
        own("EP_TMUX", real.display().to_string()),
        own(
            "EP_TRACE",
            rig.scratch.join("ep.trace").display().to_string(),
        ),
        own(
            "EP_BLIND",
            rig.scratch.join("ep.blind").display().to_string(),
        ),
    ];
    envs.extend(
        arms.iter()
            .map(|(key, value)| own(key, (*value).to_owned())),
    );
    envs
}

/// The next frame is drawn when the paste lands.
pub(super) fn on_paste(rig: &Rig, frame: &str, mark: &str) -> Vec<(String, String)> {
    rig.arm_frame("onpaste", frame);
    shim(rig, &[("EP_AWAIT_ON", "paste"), ("EP_AWAIT", mark)])
}

/// The next frame is drawn when the first Enter lands.
pub(super) fn on_enter(rig: &Rig, frame: &str, mark: &str) -> Vec<(String, String)> {
    rig.arm_frame("onenter", frame);
    shim(rig, &[("EP_AWAIT_ON", "enter"), ("EP_AWAIT", mark)])
}

/// `seat`'s clear frame with ae's own paste still standing in its box. The words
/// `still here` above the box tell this frame from the one before the Enter.
fn staged_frame(seat: Seat) -> String {
    let paste = format!("⟦ae:msg from tui⟧\n  {BODY}");
    let staged = if seat.tool == "claude" {
        seat.clear.replace("❯\u{a0}", &format!("❯\u{a0}{paste}"))
    } else {
        seat.clear.replace(CODEX_PLACEHOLDER, &paste)
    };
    assert_ne!(
        staged, seat.clear,
        "setup: the paste is drawn: {}",
        seat.tool
    );
    let unmarked = staged;
    let staged = unmarked.replacen("\n\n", "\nstill here\n", 1);
    assert_ne!(
        staged, unmarked,
        "setup: a blank row above the box: {}",
        seat.tool
    );
    assert!(
        ae::watchdog::human_prompt_class(&plain(&staged), seat.tool).is_none(),
        "setup: the own paste is no question: {}",
        seat.tool
    );
    staged
}

/// ae's paste still stands after the first Enter, so ae presses again; the
/// question is drawn when the second Enter lands.
fn on_second_enter(rig: &Rig, seat: Seat) -> Vec<(String, String)> {
    rig.arm_frame("onenter", &staged_frame(seat));
    let next = rig.scratch.join("ep.next");
    std::fs::write(&next, seat.question).expect("setup: the next frame");
    let next = next.display().to_string();
    let armed = rig.scratch.join("control.onenter").display().to_string();
    shim(
        rig,
        &[
            ("EP_AWAIT_ON", "enter"),
            ("EP_AWAIT", "still here"),
            ("EP_NEXT", next.as_str()),
            ("EP_ONENTER", armed.as_str()),
            ("EP_THEN", seat.mark),
        ],
    )
}

/// The screen cannot be read from `event` on.
pub(super) fn blind_on(rig: &Rig, event: &str) -> Vec<(String, String)> {
    shim(rig, &[("EP_BLIND_ON", event)])
}

fn trace(rig: &Rig) -> String {
    let trace = std::fs::read_to_string(rig.scratch.join("ep.trace")).expect("setup: the trace");
    assert!(!trace.contains("await-timeout"), "setup: {trace}");
    trace
}

pub(super) fn run(
    rig: &Rig,
    verb: &str,
    tail: &[&str],
    envs: &[(String, String)],
) -> (Option<i32>, String, String) {
    let refs: Vec<_> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    rig.run_said(verb, tail, &refs)
}

fn send(rig: &Rig, envs: &[(String, String)]) -> (Option<i32>, String, String) {
    run(rig, ae::cli::SEND, &["tui", BODY], envs)
}

const PASTE_OPEN: &[u8] = b"\x1b[200~";
const PASTE_CLOSE: &[u8] = b"\x1b[201~";

/// What ae typed after its one paste: `""` is no key, `"\r"` one Enter. `before`
/// is what it typed ahead of the paste.
fn keys_after_one_paste(rig: &Rig, before: &[u8]) -> String {
    let wire = rig.wire();
    let found = |needle: &[u8]| {
        wire.windows(needle.len())
            .enumerate()
            .filter_map(|(at, window)| (window == needle).then_some(at))
            .collect::<Vec<_>>()
    };
    let (opens, closes) = (found(PASTE_OPEN), found(PASTE_CLOSE));
    let said = String::from_utf8_lossy(&wire);
    assert_eq!((opens.len(), closes.len()), (1, 1), "one paste: {said:?}");
    assert_eq!(&wire[..opens[0]], before, "before the paste: {said:?}");
    String::from_utf8_lossy(&wire[closes[0] + PASTE_CLOSE.len()..]).into_owned()
}

/// The preserved body the diagnostics name.
fn preserved(stderr: &str) -> String {
    let path = stderr
        .split("preserved at ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no body path: {stderr}"));
    let path = path.trim_end_matches(['.', ';', ',']);
    std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{path}: {why}: {stderr}"))
}

/// Ways to say that the pasted text was not submitted.
const UNSUBMITTED: [&str; 8] = [
    "ae pressed no enter",
    "no enter was sent",
    "no enter sent",
    "enter was not sent",
    "enter was withheld",
    "enter withheld",
    "not submitted",
    "nothing was submitted",
];

/// The pane is to be looked at first, and no line advises to send again
/// without its condition. The two interrupt sentences whose words the advice
/// slice owns are left to it.
fn told_to_look(stderr: &str) {
    let lower = stderr.to_lowercase();
    assert!(
        [
            "look at the pane first",
            "check the pane before retrying",
            "check before resending",
        ]
        .iter()
        .any(|advice| lower.contains(advice)),
        "advice: {stderr}"
    );
    let advice_owned = |line: &str| {
        (line.contains("interrupt message to") && line.contains("submit not verified"))
            || (line.contains("submit unconfirmed to pane")
                && line.contains("message may not have sent"))
    };
    for line in lower.lines().filter(|line| !advice_owned(line)) {
        let line = line.replace("resend", "re-send");
        for again in ["re-send", "send again", "send it again"] {
            for (at, _) in line.match_indices(again) {
                let (before, after) = (&line[..at], &line[at + again.len()..]);
                assert!(
                    after.starts_with(" only")
                        || before.ends_with("not ")
                        || before.ends_with("never ")
                        || before.ends_with("check before "),
                    "no unconditional second send: {stderr}"
                );
            }
        }
    }
}

/// The account of a delivery stopped before its first Enter: pasted, not
/// submitted, the pane to be looked at, the body kept and named.
fn told_not_submitted(stderr: &str) {
    let lower = stderr.to_lowercase();
    assert!(
        lower.contains("paste") && UNSUBMITTED.iter().any(|said| lower.contains(said)),
        "pasted and not submitted: {stderr}"
    );
    told_to_look(stderr);
    for claim in [
        "nothing was pasted",
        "nothing pasted",
        "nothing was sent",
        "nothing further was typed",
    ] {
        assert!(!lower.contains(claim), "the text WAS pasted: {stderr}");
    }
    assert!(preserved(stderr).contains(BODY), "the body: {stderr}");
}

/// The journal of an unconfirmed `action`: one row of it, marked, and no
/// refusal before the input.
fn recorded_unconfirmed(rig: &Rig, action: &str) {
    let events = rig.events();
    let rows: Vec<_> = events
        .lines()
        .filter(|line| line.contains(&format!("\"action\":\"{action}\"")))
        .filter(|line| line.contains("[unconfirmed] "))
        .collect();
    assert_eq!(rows.len(), 1, "one unconfirmed {action}: {events}");
    assert_not_refused(rig);
}

/// The end of a delivery that was stopped before its first Enter, at a client
/// whose box ae reads: no success, the frozen words, and neither a journal row
/// that reads as possibly landed nor a refusal before the input.
fn held_as_its_own_status(rig: &Rig, (code, stdout, stderr): (Option<i32>, &str, &str)) {
    assert!(
        code.is_some_and(|code| code != 0),
        "no success: {code:?} {stderr}"
    );
    assert_eq!(stderr.matches(HELD).count(), 1, "{stderr}");
    for outcome in ["outcome: sent", "outcome: uncertain"] {
        assert!(!stdout.contains(outcome), "{stdout} {stderr}");
    }
    told_not_submitted(stderr);
    assert!(!rig.events().contains("[unconfirmed] "), "{}", rig.events());
    assert_not_refused(rig);
}

/// The end of a send that was stopped before its first Enter.
fn stopped_before_the_first_enter(rig: &Rig, seat: Seat, said: &(Option<i32>, String, String)) {
    let (code, stdout, stderr) = said;
    if seat.tool != AGY.tool {
        held_as_its_own_status(rig, (*code, stdout, stderr));
        return;
    }
    assert_eq!(*code, Some(0), "an unconfirmed send: {stderr}");
    assert_eq!(
        *stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane),
        "{stderr}"
    );
    told_not_submitted(stderr);
    recorded_unconfirmed(rig, "send");
}

fn assert_not_refused(rig: &Rig) {
    let events = rig.events();
    assert!(
        !events.contains("\"action\":\"delivery-abandoned\"")
            && !events.contains("\"action\":\"refused\""),
        "not a refusal before the input: {events}"
    );
}

// ---- the question is drawn after the paste, before the first Enter ------------

fn held_before_the_first_enter(tag: &str, seat: Seat) {
    let rig = rig_on(tag, seat);
    let envs = on_paste(&rig, seat.question, seat.mark);
    let said = send(&rig, &envs);

    assert_eq!(
        keys_after_one_paste(&rig, b""),
        "",
        "no Enter into the question: {}",
        said.2
    );
    assert_eq!(rig.transitions(), "onpaste\n", "setup: the question drew");
    let _ = trace(&rig);
    stopped_before_the_first_enter(&rig, seat, &said);
}

#[test]
fn a_claude_folder_trust_drawn_after_the_paste_gets_no_enter() {
    held_before_the_first_enter("ep-claude", CLAUDE);
}

#[test]
fn a_codex_login_drawn_after_the_paste_gets_no_enter() {
    held_before_the_first_enter("ep-cxlogin", CODEX_SIGN_IN);
}

#[test]
fn a_codex_folder_trust_drawn_after_the_paste_gets_no_enter() {
    held_before_the_first_enter("ep-cxtrust", CODEX_FOLDER);
}

#[test]
fn an_agy_folder_trust_drawn_after_the_paste_gets_no_enter() {
    held_before_the_first_enter("ep-agy", AGY);
}

// ---- the question is drawn after the first Enter ------------------------------

/// A send that was stopped with `keys` already pressed, its question drawn
/// after the last of them: no further Enter, an honest unconfirmed outcome.
fn stopped_after_enters(rig: &Rig, envs: &[(String, String)], keys: &str) {
    let (code, stdout, stderr) = send(rig, envs);

    assert_eq!(
        keys_after_one_paste(rig, b""),
        keys,
        "no Enter into the question: {stderr}"
    );
    assert_eq!(
        rig.transitions(),
        vec!["onenter\n"; keys.len()].join("app-key\n"),
        "setup: the question drew after the last key; the fake records each later key"
    );
    let _ = trace(rig);
    assert_eq!(code, Some(0), "an unconfirmed send: {stderr}");
    assert_eq!(
        stdout,
        format!("send to tui (pane {}): outcome: uncertain\n", rig.pane),
        "{stderr}"
    );
    told_to_look(&stderr);
    let lower = stderr.to_lowercase();
    assert!(
        !lower.contains("no enter was sent") && !lower.contains("no enter sent"),
        "an Enter WAS sent: {stderr}"
    );
    assert!(preserved(&stderr).contains(BODY), "the body: {stderr}");
    recorded_unconfirmed(rig, "send");
}

fn held_before_the_second_enter(tag: &str, seat: Seat) {
    let rig = rig_on(tag, seat);
    let envs = on_enter(&rig, seat.question, seat.mark);
    stopped_after_enters(&rig, &envs, "\r");
}

fn held_before_the_third_enter(tag: &str, seat: Seat) {
    let rig = rig_on(tag, seat);
    let envs = on_second_enter(&rig, seat);
    stopped_after_enters(&rig, &envs, "\r\r");
}

#[test]
fn a_claude_folder_trust_drawn_after_the_first_enter_gets_no_second_enter() {
    held_before_the_second_enter("ep-claude2", CLAUDE);
}

#[test]
fn a_codex_folder_trust_drawn_after_the_first_enter_gets_no_second_enter() {
    held_before_the_second_enter("ep-cxtrust2", CODEX_FOLDER);
}

/// Every retry reads for the question anew: a verdict from the Enter before
/// does not cover the next one.
#[test]
fn a_claude_folder_trust_drawn_after_the_second_enter_gets_no_third_enter() {
    held_before_the_third_enter("ep-claude3", CLAUDE);
}

#[test]
fn a_codex_folder_trust_drawn_after_the_second_enter_gets_no_third_enter() {
    held_before_the_third_enter("ep-cxtrust3", CODEX_FOLDER);
}

// ---- a screen ae cannot read --------------------------------------------------

fn held_on_an_unreadable_screen(tag: &str, seat: Seat) {
    let rig = rig_on(tag, seat);
    let envs = blind_on(&rig, "paste");
    let said = send(&rig, &envs);

    assert_eq!(
        keys_after_one_paste(&rig, b""),
        "",
        "no Enter on a screen ae cannot read: {}",
        said.2
    );
    assert!(
        trace(&rig).contains("blind"),
        "ae must try to read the screen before the Enter: {}",
        trace(&rig)
    );
    stopped_before_the_first_enter(&rig, seat, &said);
}

#[test]
fn a_claude_screen_ae_cannot_read_gets_no_enter() {
    held_on_an_unreadable_screen("ep-blindcl", CLAUDE);
}

#[test]
fn a_codex_screen_ae_cannot_read_gets_no_enter() {
    held_on_an_unreadable_screen("ep-blindcx", CODEX_FOLDER);
}

#[test]
fn an_agy_screen_ae_cannot_read_gets_no_enter() {
    held_on_an_unreadable_screen("ep-blindag", AGY);
}

/// Control: with the first Enter already sent, a screen ae can no longer read
/// gets no second one.
#[test]
fn a_screen_lost_after_the_first_enter_gets_no_second_enter() {
    let rig = rig_on("ep-blind2", CLAUDE);
    let envs = blind_on(&rig, "enter");
    let (code, _, stderr) = send(&rig, &envs);

    assert_eq!(keys_after_one_paste(&rig, b""), "\r", "{stderr}");
    assert!(trace(&rig).contains("blind"), "setup: {}", trace(&rig));
    assert_eq!(code, Some(0), "{stderr}");
}

/// Control: gemini has no detector row. It keeps its Enter, on a screen ae cannot
/// read and under another tool's question. opencode has rows of its own
/// (`prompt224_spec`), and the question of another tool is none of them.
#[test]
fn a_tool_without_a_row_for_the_screen_keeps_its_enter() {
    for (tag, tool, blind) in [
        ("ep-geblind", "gemini", true),
        ("ep-geask", "gemini", false),
        ("ep-ocask", "opencode", false),
    ] {
        assert!(
            ae::watchdog::human_prompt_class(CLAUDE_TRUST, tool).is_none(),
            "setup: {tool} has no row for this question"
        );
        let rig = Rig::with_frame(tag, tool, OPENCODE_CLEAR);
        let envs = if blind {
            blind_on(&rig, "paste")
        } else {
            on_paste(&rig, CLAUDE_TRUST, CLAUDE.mark)
        };
        let (code, _, stderr) = send(&rig, &envs);

        assert_eq!(keys_after_one_paste(&rig, b""), "\r", "{tag}: {stderr}");
        let _ = trace(&rig);
        assert_eq!(code, Some(0), "{tag}: {stderr}");
    }
}

// ---- every shape of the common path -------------------------------------------

#[test]
fn an_ask_and_a_review_held_at_the_enter_stay_pending() {
    for (verb, action) in [(ae::cli::ASK, "ask"), (ae::cli::REVIEW, "review")] {
        let rig = rig_on(&format!("ep-{action}"), CLAUDE);
        let envs = on_paste(&rig, CLAUDE.question, CLAUDE.mark);
        let (code, stdout, stderr) = run(&rig, verb, &["tui", BODY], &envs);

        assert_eq!(
            keys_after_one_paste(&rig, b""),
            "",
            "{action}: no Enter: {stderr}"
        );
        let _ = trace(&rig);
        let id = request_id(&stdout, &stderr);
        let request = ae::reply::find(&rig.dir, &id)
            .unwrap_or_else(|| panic!("{action}: no request {id:?}: {stderr}"));
        assert_eq!(request.status, ae::requests::Status::Pending, "{action}");
        held_as_its_own_status(&rig, (code, &stdout, &stderr));
    }
}

/// Nothing was submitted, so the request stays open for the reply that follows.
#[test]
fn a_reply_held_at_the_enter_leaves_its_request_open() {
    let rig = rig_on("ep-reply", CLAUDE);
    rig.seed_human_request();
    let envs = on_paste(&rig, CLAUDE.question, CLAUDE.mark);
    let (code, stdout, stderr) = run(&rig, ae::cli::REPLY, &[HUMAN_REQUEST, BODY], &envs);

    assert_eq!(keys_after_one_paste(&rig, b""), "", "no Enter: {stderr}");
    let _ = trace(&rig);
    held_as_its_own_status(&rig, (code, &stdout, &stderr));
    assert_eq!(
        ae::reply::find(&rig.dir, HUMAN_REQUEST)
            .expect("the request")
            .status,
        ae::requests::Status::Pending,
        "{}",
        rig.events()
    );
}

#[test]
fn an_interrupt_with_text_held_at_the_enter_gets_none() {
    let rig = rig_on("ep-int", CLAUDE);
    let envs = on_paste(&rig, CLAUDE.question, CLAUDE.mark);
    let (code, _, stderr) = run(&rig, ae::cli::INTERRUPT, &["tui", BODY], &envs);

    assert_eq!(
        keys_after_one_paste(&rig, b"\x1b"),
        "",
        "the Escape, the paste and no Enter: {stderr}"
    );
    let _ = trace(&rig);
    assert_eq!(code, Some(1), "an unconfirmed interrupt: {stderr}");
    told_not_submitted(&stderr);
    assert!(
        !stderr.contains("message withheld"),
        "the message was pasted, not withheld: {stderr}"
    );
    let events = rig.events();
    assert!(
        !events.contains("\"action\":\"interrupt\""),
        "no delivered interrupt: {events}"
    );
    assert_not_refused(&rig);
}

/// The variable that turns a test of this file into its own sender: the shim
/// stands on a `PATH` only a child process can have.
const CHILD: &str = "AE_EP_CHILD_DIR";

/// The child's side: deliver one `shape` to the pane its environment names and
/// write down what came back.
fn child_delivery(dir: &Path, shape: Shape) {
    let scratch = dir
        .parent()
        .and_then(Path::parent)
        .expect("setup: scratch")
        .to_owned();
    let session = dir
        .file_name()
        .and_then(|name| name.to_str())
        .expect("setup: session");
    let server = ServerId::Selected(Selector::Socket(scratch.join("sock")));
    let pane = std::env::var("AE_EP_CHILD_PANE").expect("setup: pane");
    let context = shape == Shape::Context;
    let request = Request {
        dir,
        server: &server,
        pane: &pane,
        logged_target: "tui",
        target_session: session,
        pane_slot: "main",
        own_session: session,
        action: if context { "context" } else { "acceptance" },
        reference: "ep-shape",
        actor: "tui",
        body: BODY,
        shape,
        defer: Duration::from_secs(2),
        composed: Composed::NONE,
    };
    let mut err = Vec::new();
    let result = if context {
        let done = deliver_composed(&request, || Some(BODY.to_owned()), &mut err)
            .expect("setup: context delivery");
        format!("{done:?}")
    } else {
        let done = deliver(&request, &mut err).expect("setup: delivery");
        format!("{:?}", Some(done))
    };
    std::fs::write(scratch.join("child.result"), result).expect("setup: result");
    std::fs::write(scratch.join("child.stderr"), err).expect("setup: stderr");
}

fn held_in_process(test: &str, tag: &str, shape: Shape) {
    if let Some(dir) = std::env::var_os(CHILD) {
        child_delivery(Path::new(&dir), shape);
        return;
    }
    let rig = rig_on(tag, CLAUDE);
    let envs = on_paste(&rig, CLAUDE.question, CLAUDE.mark);
    let executable = std::env::current_exe().expect("setup: the test executable");
    let mut child = super::super::cli::helper(&executable);
    child
        .args(["--exact", test])
        .envs(envs.iter().map(|(key, value)| (key, value)))
        .env(CHILD, &rig.dir)
        .env("AE_EP_CHILD_PANE", &rig.pane);
    let output = child.output().expect("setup: the child");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "setup: the child: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let read = |name: &str| std::fs::read_to_string(rig.scratch.join(name)).expect("setup: child");
    let (result, stderr) = (read("child.result"), read("child.stderr"));

    assert_eq!(keys_after_one_paste(&rig, b""), "", "no Enter: {stderr}");
    let _ = trace(&rig);
    // The variant the callers key on, so that none of them pastes it again. A
    // launch keeps the unconfirmed one: a spawn brief's retry gives up on it.
    if shape == Shape::Launch {
        assert!(
            result.starts_with("Some(Err(Unconfirmed {") && result.contains("notice: false"),
            "pasted and unconfirmed, not a refusal: {result} {stderr}"
        );
    } else {
        assert!(
            result.starts_with("Some(Err(")
                && !result.contains("Unconfirmed")
                && !result.contains("Abandoned"),
            "pasted and not submitted, a status of its own: {result} {stderr}"
        );
        assert_eq!(stderr.matches(HELD).count(), 1, "{stderr}");
    }
    told_not_submitted(&stderr);
}

#[test]
fn a_launch_brief_held_at_the_enter_is_unconfirmed() {
    held_in_process(
        "deliver::enterprompt_spec::a_launch_brief_held_at_the_enter_is_unconfirmed",
        "ep-launch",
        Shape::Launch,
    );
}

#[test]
fn a_context_notice_held_at_the_enter_has_a_status_of_its_own() {
    held_in_process(
        "deliver::enterprompt_spec::a_context_notice_held_at_the_enter_has_a_status_of_its_own",
        "ep-ctx",
        Shape::Context,
    );
}

// ---- nothing pastes or submits it again ---------------------------------------

#[test]
fn a_held_enter_is_never_offered_for_an_automatic_retry() {
    for action in ["quota-advisory", "dead-notice"] {
        let rig = rig_on(&format!("ep-r-{action}"), CLAUDE);
        let mut envs = on_paste(&rig, CLAUDE.question, CLAUDE.mark);
        envs.push(("_AE_EVENT_ACTION".to_owned(), action.to_owned()));
        let (_, stdout, stderr) = send(&rig, &envs);

        assert_eq!(
            keys_after_one_paste(&rig, b""),
            "",
            "{action}: no Enter: {stderr}"
        );
        let _ = trace(&rig);
        assert!(
            !stdout.lines().any(|line| line == RETRYABLE),
            "{action}: a retry would paste it twice: {stdout}{stderr}"
        );
        assert_not_refused(&rig);
    }
}

/// The held text stands in the box, folded into a chip. No later delivery presses
/// Enter on it.
#[test]
fn a_held_paste_gets_no_enter_from_a_later_delivery() {
    // Muse has detector rows, and this fake folds a long paste into a chip.
    let rig = Rig::with_mode("ep-chip", "muse", 0, "chipfold");
    let drain = |rig: &Rig| {
        let mark = rig.scratch.join("control.drain");
        std::fs::write(&mark, "").expect("setup: drain");
        assert!(
            await_evidence(WITNESS_WAIT, || (!mark.exists()).then_some(())).is_some(),
            "setup: the fake TUI never drained its input"
        );
    };
    let screen = |rig: &Rig| rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]).1;
    let long = format!("{BODY} {}", "word ".repeat(60));
    let envs = blind_on(&rig, "paste");
    let (_, _, first) = run(&rig, ae::cli::SEND, &["tui", &long], &envs);
    drain(&rig);
    assert_eq!(rig.enter_count(), 0, "the held paste: {first}");
    assert!(
        screen(&rig).contains("[Pasted Content "),
        "setup: the chip stands: {}",
        screen(&rig)
    );
    let wire = std::fs::read(rig.scratch.join("received.wire")).expect("setup: wire");

    let (code, _, stderr) = rig.run_said(
        ae::cli::SEND,
        &["tui", "a later turn"],
        &[("AE_SEND_DEFER_SEC", "3")],
    );
    drain(&rig);

    assert_eq!(rig.enter_count(), 0, "ae pressed Enter on it: {stderr}");
    assert_eq!(
        std::fs::read(rig.scratch.join("received.wire")).expect("setup: wire"),
        wire,
        "the pane was typed into: {stderr}"
    );
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(rig.submitted(), "", "the held text went out");
}

/// The held pane carries the chip mark. While the question still stands, the
/// next send is refused as at any question, and never says to press Enter:
/// that Enter would answer it. Once the question is gone and the held text
/// still stands, the chip advice comes as before. Each refusal reads the
/// screen once.
#[test]
fn a_held_pane_still_asking_names_the_question_and_never_says_press_enter() {
    const CHIP_ADVICE: &str = "may still hold a [Pasted Content] chip ae refused";
    // Codex has a detector row, and its folder trust reads as an occupied box.
    let rig = rig_on("ep-standing", CODEX_FOLDER);
    let envs = on_paste(&rig, CODEX_FOLDER.question, CODEX_FOLDER.mark);
    let (_, _, held) = send(&rig, &envs);
    assert_eq!(
        keys_after_one_paste(&rig, b""),
        "",
        "the held Enter: {held}"
    );
    let marked = || {
        let option = ["show-options", "-pqv", "-t", &rig.pane, "@ae_refused_chip"];
        !rig.tmux(&option).1.trim().is_empty()
    };
    assert!(marked(), "setup: the held paste is marked: {held}");

    let next_send = || {
        let envs = shim(&rig, &[("AE_SEND_DEFER_SEC", "0")]);
        let _ = std::fs::remove_file(rig.scratch.join("ep.trace"));
        let (wire, events) = (rig.wire(), rig.events());
        let (code, _, stderr) = run(&rig, ae::cli::SEND, &["tui", "a later turn"], &envs);
        assert_eq!(code, Some(1), "{stderr}");
        assert_eq!(rig.wire(), wire, "nothing typed: {stderr}");
        let reads = trace(&rig)
            .lines()
            .filter(|line| *line == "capture-pane")
            .count();
        assert_eq!(reads, 1, "no extra screen read: {stderr}");
        (stderr, events)
    };

    let (stderr, events) = next_send();
    Rig::human_refusal(&stderr, CODEX_FOLDER.mark);
    assert!(
        !stderr.to_lowercase().contains("press enter"),
        "that Enter would answer the question: {stderr}"
    );
    rig.abandoned_since(&events);
    assert!(marked(), "the mark outlives the question: {stderr}");

    let chip = CODEX_CLEAR.replace(CODEX_PLACEHOLDER, "[Pasted Content 1042 chars]");
    assert_ne!(chip, CODEX_CLEAR, "setup: the chip is drawn");
    assert!(
        ae::watchdog::human_prompt_class(&plain(&chip), "codex").is_none(),
        "setup: the question is gone"
    );
    std::fs::write(rig.scratch.join("control"), chip).expect("setup: the answered frame");
    let (stderr, _) = next_send();
    assert!(
        stderr.contains(CHIP_ADVICE) && stderr.contains("press Enter there"),
        "the chip advice as before: {stderr}"
    );
}

// ---- the reads ahead of an Enter ----------------------------------------------

/// The screen reads ahead of each Enter, counted from the paste or from the
/// Enter before.
fn reads_before_each_enter(rig: &Rig) -> Vec<usize> {
    let trace = trace(rig);
    let mut counts = Vec::new();
    let mut reads = 0;
    for line in trace.lines().skip_while(|line| *line != "paste").skip(1) {
        match line {
            "capture-pane" => reads += 1,
            "enter" => counts.push(std::mem::take(&mut reads)),
            _ => {}
        }
    }
    counts
}

/// One frame can show both that no question stands there and that the box holds
/// ae's paste. A second one is allowed where ae reads the box, and no Enter goes
/// out unseen.
#[test]
fn every_enter_follows_one_or_two_screen_reads_for_a_tool_with_rows() {
    let (claude_staged, codex_staged) = (staged_frame(CLAUDE), staged_frame(CODEX_FOLDER));
    let mut seen = Vec::new();
    // A staged box after Enter is retried twice; agy, opencode and gemini have no
    // modelled box, so theirs is the one Enter. gemini has no row to read for.
    for (tool, clear, staged) in [
        ("claude", CLAUDE_CLEAR, Some(claude_staged.as_str())),
        ("codex", CODEX_CLEAR, Some(codex_staged.as_str())),
        ("agy", AGY_CLEAR, None),
        ("opencode", OPENCODE_CLEAR, None),
        ("gemini", OPENCODE_CLEAR, None),
    ] {
        let rig = Rig::with_frame(&format!("ep-reads-{tool}"), tool, clear);
        if let Some(staged) = staged {
            rig.arm_frame("onenter", staged);
        }
        let arms: &[(&str, &str)] = if staged.is_some() {
            &[("EP_AWAIT_ON", "enter"), ("EP_AWAIT", "still here")]
        } else {
            &[]
        };
        let envs = shim(&rig, arms);
        let (code, _, stderr) = send(&rig, &envs);

        assert_eq!(code, Some(0), "{tool}: {stderr}");
        let _ = rig.wire();
        seen.push((tool, reads_before_each_enter(&rig)));
    }
    for (tool, reads) in &seen[..2] {
        assert_eq!(reads.len(), 3, "{tool}: {reads:?}");
        assert!(
            reads.iter().all(|count| (1..=2).contains(count)),
            "{tool}: {reads:?}"
        );
    }
    assert_eq!(
        seen[2..],
        [("agy", vec![1]), ("opencode", vec![1]), ("gemini", vec![0])]
    );
}

// ---- a quoted question is no question -----------------------------------------

/// Control: the question quoted in the history above a clear box, drawn after
/// the paste, does not stop the Enter.
#[test]
fn a_question_quoted_in_the_history_still_gets_its_enter() {
    let claude_box: Vec<_> = CLAUDE_CLEAR.lines().skip(3).take(3).collect();
    let agy_box: Vec<_> = AGY_CLEAR.trim_end().lines().skip(7).collect();
    for (seat, composer) in [(CLAUDE, claude_box), (AGY, agy_box)] {
        let quoted = format!(
            "Quoted historical modal:\n{}\n{}",
            seat.question.trim_end(),
            composer.join("\n")
        );
        assert!(
            ae::watchdog::human_prompt_class(&quoted, seat.tool).is_none(),
            "setup: a quote above the box is not live: {}",
            seat.tool
        );
        let rig = rig_on(&format!("ep-history-{}", seat.tool), seat);
        let envs = on_paste(&rig, &quoted, "Quoted historical modal:");
        let (code, _, stderr) = send(&rig, &envs);

        assert_eq!(
            keys_after_one_paste(&rig, b""),
            "\r",
            "{}: {stderr}",
            seat.tool
        );
        assert_eq!(
            rig.transitions(),
            "onpaste\napp-key\n",
            "setup: the quote drew before the key"
        );
        let _ = trace(&rig);
        assert_eq!(code, Some(0), "{}: {stderr}", seat.tool);
    }
}

/// Control: one question line that ae's own paste quotes does not stop the Enter.
#[test]
fn a_question_line_quoted_in_the_box_still_gets_its_enter() {
    const QUOTE: &str = "Quick safety check: Is this a project you created or one you trust?";
    let claude = CLAUDE_CLEAR.replace("❯\u{a0}", &format!("❯\u{a0}⟦ae:msg from tui⟧\n  {QUOTE}"));
    let agy = AGY_CLEAR.replace("\n>\n", "\n> Do you trust the contents of this project?\n");
    for (seat, body, quoted) in [(CLAUDE, QUOTE, claude), (AGY, BODY, agy)] {
        assert_ne!(quoted, seat.clear, "setup: the quote is in the box");
        assert!(
            ae::watchdog::human_prompt_class(&quoted, seat.tool).is_none(),
            "setup: one quoted line is not live: {}",
            seat.tool
        );
        let rig = rig_on(&format!("ep-boxed-{}", seat.tool), seat);
        rig.arm_frame("onenter", seat.clear);
        let envs = on_paste(&rig, &quoted, seat.mark);
        let (code, _, stderr) = run(&rig, ae::cli::SEND, &["tui", body], &envs);

        assert_eq!(
            keys_after_one_paste(&rig, b""),
            "\r",
            "{}: {stderr}",
            seat.tool
        );
        let _ = trace(&rig);
        assert_eq!(code, Some(0), "{}: {stderr}", seat.tool);
    }
}
