//! An `ae refresh` that fails after the seat was started again, and one that takes minutes: what a
//! person reads, what stays in the seat's input box, and what becomes of the request of ae.

use super::{
    RefreshRig, SESSION_ID, TRUST, WAIT, await_compact, await_fact, compact_receipts, conclude,
    refresh_checkpoint, role, tmux_shim,
};
use crate::cli::{OwnedChild, bounded};
use crate::web_run::lines;
use ae::json::Value;
use ae::requests::{Status, states};
use std::fs;
use std::io::Read as _;
use std::process::Stdio;
use std::time::Duration;

/// What a case lets the fake tool do, each once a file of that name stands beside its control file.
pub(super) const TRAPS: [(&str, &str); 3] = [
    // `.beside`: a person types beside the paste as it lands.
    (
        "$buf .= ' HUMAN-DRAFT' if $mode eq 'humanafter' && !$human_done++;",
        "$buf .= ' my own words' if -e \"$control.beside\";",
    ),
    // `.dialog`: a question of the tool covers the box as the command lands.
    (
        "draw($buf, 1) if $marker_secs == 0;",
        "if ($buf =~ m{\\A/compact} && -e \"$control.dialog\") {
            (my $frame = $control) =~ s{control\\z}{frame-override};
            rename(\"$control.dialog\", $frame) or die 'dialog';
        }
        draw($buf, 1) if $marker_secs == 0;",
    ),
    // `.swallow`: the tool takes the Enter of the command and keeps the command in its box.
    (
        "if ($mode eq 'swallow') {",
        "if ($buf =~ m{\\A/compact} && -e \"$control.swallow\") {",
    ),
];

/// A tmux that refuses every Enter once `deny-enter` stands in the scratch directory.
const NO_ENTER: &str = r"#!/usr/bin/perl
use strict;
use warnings;
exit 1 if $ARGV[-1] eq 'Enter' && -e '__DENY__';
exec '__REAL__', @ARGV or die 'tmux';
";

fn stopped(agent: &str) -> String {
    format!(
        "ae refresh: '{agent}' was stopped and runs its conversation again. It saves its state next (up to 5 minutes)."
    )
}

fn saved(agent: &str) -> String {
    format!("ae refresh: '{agent}' saved its state. It compacts next (up to 10 minutes).")
}

/// The last line of a refresh that failed for `reason` and may have left text in the box.
fn left(fixture: &RefreshRig, reason: &str) -> String {
    let (agent, session) = (&fixture.agent, &fixture.rig.session);
    format!(
        "ae refresh: failed ({reason}). '{agent}' runs its conversation again, but ae does not count its instructions as current. Read ae brief {session} before you decide on another refresh. Its input box may still hold unsent text of ae. Check and clear the box in its pane before you send to it or refresh it again."
    )
}

/// What `child` said on stderr, once it failed with nothing on stdout.
fn failure(child: OwnedChild) -> String {
    let output = bounded(child, WAIT).expect("the refresh returned");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `key` of the one row of `action`.
fn told(fixture: &RefreshRig, action: &str, key: &str) -> String {
    let rows: Vec<Value> = fixture
        .events()
        .into_iter()
        .filter(|row| row.get_str("action") == Some(action))
        .collect();
    assert_eq!(rows.len(), 1, "one {action}: {rows:?}");
    rows[0].get_str(key).unwrap_or_default().to_owned()
}

/// The status of the one checkpoint request, and the words that its row shows.
fn request(fixture: &RefreshRig) -> (Status, String) {
    let requests = states(fixture.rig.complete_events().as_bytes());
    assert_eq!(requests.len(), 1, "one request: {requests:?}");
    let words = String::from_utf8_lossy(&requests[0].summary).into_owned();
    (requests[0].status, words)
}

/// A person types in the seat's box as the request of ae lands there, so ae presses no Enter. The
/// person at the terminal learns that the text still stands there, and the seat owes no answer.
///
/// RED on `e8612405a`: the reason is `skipped (busy)`, no line names the box, and the request waits.
///
/// Kills: a paste that is reported as a busy seat, an open request that nobody reads, and a key of ae
/// that sends or removes what a person typed.
#[test]
fn a_refresh_whose_request_stays_in_the_box_says_so_and_withdraws_it() {
    let fixture = RefreshRig::new("rfstays", "codex", "spawned.0");
    fixture.stale();
    fs::write(fixture.rig.scratch.join("control.beside"), "").expect("somebody types");

    let said = failure(fixture.start_refresh(None, &["scout"]));

    assert_eq!(told(&fixture, "ask", "unverifiable"), "paste-held", "SETUP");
    let reason = "not-dispatched: not dispatched (paste held)";
    let failed = fixture.phase("failed").expect("the end row");
    assert_eq!(
        (
            said,
            failed.get_str("reason").unwrap_or_default(),
            told(&fixture, "seat-compact", "reason"),
            request(&fixture),
        ),
        (
            format!("{}\n{}\n", stopped("scout"), left(&fixture, reason)),
            reason,
            "paste held".to_owned(),
            (
                Status::Cancelled,
                format!("withdrawn: ae refresh failed ({reason})"),
            ),
        )
    );
    let joined = ["capture-pane", "-p", "-J", "-t", &fixture.pane];
    let screen = fixture.rig.tmux(&joined).1;
    assert!(
        screen.contains("SEATS CHECKPOINT") && screen.contains("my own words"),
        "all of it still stands in the box: {screen}"
    );
    assert_eq!(fixture.rig.received(), "", "and nothing was sent");
}

/// The seat answered, and the command of the compaction stays in its box: `trap` stops its Enter.
/// The end of the refresh names the box beside the reason, and the answered request stays answered.
fn the_command_stays(tag: &str, trap: &str, word: &str) {
    let fixture = RefreshRig::new(tag, "claude", "main");
    fixture.stale();
    let scratch = &fixture.rig.scratch;
    let deny = scratch.join("deny-enter").display().to_string();
    tmux_shim(&fixture, &NO_ENTER.replace("__DENY__", &deny));
    let (child, _, ask) = refresh_checkpoint(&fixture, None, &[]);
    fs::write(scratch.join(trap), TRUST).expect("a trap for the command");
    fixture.answer(&ask);

    let said = failure(child);

    let reason = format!("not-dispatched: not dispatched ({word})");
    assert_eq!(
        said.lines().collect::<Vec<_>>(),
        [stopped("lead"), saved("lead"), left(&fixture, &reason)]
    );
    assert_eq!(compact_receipts(&fixture), 0, "SETUP: it was never sent");
    assert_eq!(request(&fixture), (Status::Replied, "saved".to_owned()));
}

/// RED on `e8612405a`: one line, without a word about the box. The same holds for the next two.
///
/// Kills: advice for a held request alone.
#[test]
fn a_command_whose_enter_the_tool_swallows_is_named_as_text_in_the_box() {
    the_command_stays("rfswallow", "control.swallow", "staged text");
}

#[test]
fn a_command_that_lands_behind_a_question_is_named_as_text_in_the_box() {
    the_command_stays(
        "rfdialog",
        "control.dialog",
        "Enter withheld at the prompt check",
    );
}

#[test]
fn a_command_whose_enter_tmux_refuses_is_named_as_text_in_the_box() {
    the_command_stays("rfnoenter", "deny-enter", "enter failed");
}

/// A refresh takes minutes. The person sees each step as it begins, and the result as before.
///
/// RED on `e8612405a`: stderr stays silent until the end.
///
/// Kills: lines that a buffer holds back until the command ends.
#[test]
fn a_person_sees_each_step_while_the_refresh_runs() {
    let fixture = RefreshRig::new("rfsteps", "claude", "main");
    fixture.stale();
    let (mut child, pid, ask) = refresh_checkpoint(&fixture, None, &[]);
    let shown = lines(child.stderr.take());
    let mut stdout = child.stdout.take().expect("piped");
    let next = || shown.recv_timeout(Duration::from_secs(10)).ok();

    let asked = next();
    fixture.answer(&ask);
    await_compact(&fixture, &mut child);
    let sent = next();
    conclude(&fixture, child, pid, "human");

    assert_eq!([asked, sent], [stopped("lead"), saved("lead")].map(Some));
    assert_eq!(shown.iter().collect::<Vec<_>>(), [""; 0], "and no more");
    let mut result = String::new();
    stdout.read_to_string(&mut result).expect("the result");
    assert_eq!(
        result,
        format!(
            "refreshed {}:lead — resumed with the current instructions and compacted\n",
            fixture.rig.session
        )
    );
}

/// Control for the steps: the terminal of the orchestrator is gone, and the refresh still ends with
/// every row of its own journal and with the result in the journal of the orchestrator.
#[test]
fn a_closed_stderr_costs_the_orchestrator_no_result() {
    let fixture = RefreshRig::new("rfclosed", "codex", "main");
    fixture.stale();
    let dispatcher = role(&fixture);
    let bound = ["lead", "--expect-uuid", SESSION_ID];
    let mut child = fixture.start_refresh(Some(&dispatcher.pane), &bound);
    drop(child.stderr.take());
    let ask = fixture.wait_event(&mut child, |row| row.get_str("action") == Some("ask"));
    await_fact("the checkpoint reached the tool", || {
        let reference = ask.get_str("ref").expect("checkpoint reference");
        fixture.rig.received().contains(reference).then_some(())
    });
    let pid = fixture.rig.tool_pid(&fixture.pane, "codex");
    fixture.answer(&ask);
    await_compact(&fixture, &mut child);
    conclude(
        &fixture,
        child,
        pid.expect("a running tool"),
        "ae/orchestrator",
    );
    let ledger = crate::o2guard_p2_spec::ledger(&dispatcher.dir);
    assert!(ledger.contains(r#""action":"dispatch-result""#), "{ledger}");
}

/// `ae compact` meets the same box. Its report names the paste and the way out for this seat.
///
/// RED on `e8612405a`: `skipped (busy)`, and no advice.
///
/// Kills: a new word without a way out, and the advice for a command that never went in.
#[test]
fn ae_compact_names_a_request_that_stays_in_the_box() {
    let fixture = RefreshRig::new("rfword", "codex", "main");
    fs::write(fixture.rig.scratch.join("control.beside"), "").expect("somebody types");
    let child = fixture
        .command(None, &["compact", &fixture.rig.session])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ae compact");

    let output = bounded(child, WAIT).expect("ae compact returned");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(told(&fixture, "ask", "unverifiable"), "paste-held", "SETUP");
    let report = String::from_utf8_lossy(&output.stdout);
    let (word, rest) = report.split_once(" main (").expect("a line for the seat");
    let advice = rest.split_once(") — ").map_or("", |(_, advice)| advice);
    assert_eq!(
        (word, advice, told(&fixture, "seat-compact", "reason")),
        (
            "not dispatched (paste held)",
            format!("Look at the pane first ({}): the unsent checkpoint request may stand in its input box. Clear the box before another send.\n", fixture.pane).as_str(),
            "paste held".to_owned(),
        )
    );
}
