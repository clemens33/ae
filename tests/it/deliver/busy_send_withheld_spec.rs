//! A busy steer that ae refuses between its marker and its paste gives the ask
//! back: the attempt is withdrawn, nothing reaches the pane, and the same ask
//! is delivered once when its seat is proved again.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private fixture failures need their causal context"
)]

use super::super::{OTHER_THREAD, append, event_row};
use super::{
    ACTIVE, BODY, CARRY_WAIT, Cut, Event, Rig, SECOND, THREAD, TestClock, Value, Web, Writer,
    add_receipt, append_ask, assert_kept_drafts, assert_wire, await_evidence, await_web, fs,
    holds_admission, reach, read_paste, request_id, rollout_path, rows, title_for, web_pauses,
    wire, wrapper, writer,
};

/// Holds the writer's first `load-buffer` (`cut`: its marker stands, its copy
/// is gone, its second look has not begun) and its first `delete-buffer`
/// (`undo`: the second look refused, the copy is not back yet). Each hold ends
/// when the test releases it, when its owner dies, or at its own deadline.
const TMUX_HOLD: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use FindBin qw($Bin);
use Time::HiRes qw(sleep);
my $real = $ENV{CHATQ2_FIXTURE_TMUX};
my $root = "$Bin/..";
my $owner = getppid();
my %holds = ('load-buffer' => 'cut', 'delete-buffer' => 'undo');
my ($hold, $buffer) = ('', '');
for (my $i = 0; $i < $#ARGV; ++$i) {
    $hold = $holds{$ARGV[$i]} if $holds{$ARGV[$i]};
    $buffer = $ARGV[$i+1] if $ARGV[$i] eq '-b';
}
if (!$hold || $buffer !~ /^ae-send-$owner-/ || -e "$root/$hold-reached") {
    exec {$real} $real, @ARGV;
    die $!;
}
open(my $out, '>', "$root/$hold-next") or die $!;
print {$out} "$owner\n";
close($out) or die $!;
rename("$root/$hold-next", "$root/$hold-reached") or die $!;
for (1..900) {
    exit 1 if getppid() != $owner;
    if (-e "$root/$hold-release") {
        exec {$real} $real, @ARGV;
        die $!;
    }
    sleep(0.05);
}
die "test did not release the private transport hold";
"#;

/// The terminal chat of `writer`, with [`TMUX_HOLD`] before its tmux.
fn chat_with_holds(writer: &Writer) -> String {
    let (bin, tmux) = wrapper(writer, Cut::BeforePaste);
    let shim = bin.join("tmux");
    fs::write(&shim, TMUX_HOLD).expect("SETUP: private tmux shim");
    crate::warm::script(&shim);
    let pane = writer.console_with_tmux_wrapper(true, Some((&bin, &tmux)));
    writer.tmux(&[
        "resize-window",
        "-t",
        &writer.tool.pane,
        "-x",
        "720",
        "-y",
        "40",
    ]);
    writer.tool.frame_barrier();
    pane
}

fn release(writer: &Writer, hold: &str) {
    fs::write(writer.root.join(format!("{hold}-release")), "").expect("release the held transport");
}

/// Name `to` instead of `from` as the seat's conversation, in one step.
fn rebind(rig: &Rig, from: &str, to: &str) {
    let path = rig.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("SETUP: seat record");
    let row = |thread: &str| format!("harness_session.main={thread}\n");
    assert_eq!(meta.matches(&row(from)).count(), 1, "SETUP: one binding");
    let next = rig.dir.join("meta-next");
    fs::write(&next, meta.replace(&row(from), &row(to))).expect("SETUP: next seat record");
    fs::rename(next, path).expect("SETUP: publish the seat record");
}

fn retitle(rig: &Rig, title: &str) {
    let (ok, output) = rig.tmux(&["select-pane", "-t", &rig.pane, "-T", title]);
    assert!(ok, "SETUP: pane title: {output}");
}

/// The browser shows the ask `body`, so its view is as new as that row, and no
/// pause of `id`.
fn no_pause_beside(web: &Web, body: &str, id: &str) {
    let chat = await_web(web, |lane| {
        let Some(Value::Arr(rows)) = lane.get("rows") else {
            return false;
        };
        rows.iter().any(|row| {
            row.get_str("kind") == Some("asked")
                && row
                    .get_str("body")
                    .is_some_and(|shown| shown.contains(body))
        })
    });
    assert_eq!(web_pauses(&chat, id), 0, "{}", chat.render());
}

/// `row` is a steer row of `id`; its summary.
fn steer_of<'a>(row: &'a Event, id: &str) -> &'a str {
    assert_eq!(row.reference.as_deref(), Some(id));
    row.summary.as_deref().expect("steer summary")
}

/// Between the marker and the paste the seat's record names another
/// conversation that passes every check by itself: only the comparison with
/// the seat of the first look can refuse it.
#[test]
fn a_conversation_changed_before_the_paste_withdraws_and_delivers_the_ask_once_later() {
    let writer = writer("sr-withheld");
    let rig = &writer.tool;
    let pane = chat_with_holds(&writer);
    let reached = reach(&writer, &pane, Cut::BeforePaste);

    let other = rollout_path(rig, OTHER_THREAD);
    append(&other, event_row(ACTIVE, "task_started"));
    let other_rollout = fs::read(&other).expect("SETUP: other rollout");
    rebind(rig, THREAD, OTHER_THREAD);
    retitle(rig, &title_for(OTHER_THREAD));
    release(&writer, "cut");

    // A refusal drops the loaded buffer before it gives the copy back.
    let refused = writer.root.join("undo-reached");
    await_evidence(CARRY_WAIT, || {
        (refused.is_file() || !wire(rig).is_empty()).then_some(())
    })
    .expect("the held attempt neither refused nor pasted");
    assert_wire(rig, "");

    // With this title no later attempt starts, so what follows stands still.
    retitle(rig, "no codex conversation");
    release(&writer, "undo");
    await_evidence(CARRY_WAIT, || (!holds_admission(&rig.dir)).then_some(()))
        .expect("the refused attempt kept the admission");

    let marked = rows(rig, "steer-input");
    let withdrawn = rows(rig, "steer-withdrawn");
    assert_eq!(
        (marked.len(), withdrawn.len()),
        (1, 1),
        "one attempt, withdrawn"
    );
    let copy = format!("@lead {BODY}");
    let digest = ae::install::sha256_hex(copy.as_bytes());
    assert_eq!(
        steer_of(&marked[0], &reached.id),
        format!("{} {digest}", steer_of(&withdrawn[0], &reached.id)),
        "the withdrawal names the marked attempt of this copy"
    );
    assert_kept_drafts(&rig.dir, &[copy.as_bytes()]);
    assert!(writer.asks().is_empty());
    append_ask(rig, SECOND, "Other ask read control");
    let clock = TestClock::new();
    let web = Web::live(rig, &clock, 0);
    no_pause_beside(&web, "Other ask read control", &reached.id);
    assert_wire(rig, "");

    rebind(rig, OTHER_THREAD, THREAD);
    retitle(rig, &title_for(THREAD));
    let payload = read_paste(rig, true);
    assert_eq!(request_id(&payload, BODY), reached.id);
    add_receipt(rig, ACTIVE, &payload);
    let own = || -> Vec<Event> {
        let asks = writer.asks().into_iter();
        asks.filter(|ask| ask.reference.as_deref() != Some(SECOND))
            .collect()
    };
    await_evidence(CARRY_WAIT, || (!own().is_empty()).then_some(()))
        .expect("the second attempt settled its receipt");
    let asks = own();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].reference.as_deref(), Some(reached.id.as_str()));
    assert!(asks[0].unverifiable.is_none());
    assert_eq!(asks[0].summary.as_deref(), Some(BODY));

    let marked = rows(rig, "steer-input");
    assert_eq!((marked.len(), rows(rig, "steer-withdrawn").len()), (2, 1));
    let second = steer_of(&marked[1], &reached.id);
    assert!(second.ends_with(&format!(" {digest}")), "{second}");
    assert_ne!(second, steer_of(&marked[0], &reached.id), "a new attempt");
    clock.advance(10);
    no_pause_beside(&web, BODY, &reached.id);
    assert_eq!(read_paste(rig, true), payload, "one paste and one Enter");
    assert_eq!(fs::read(&other).expect("other rollout"), other_rollout);
}
