//! Frozen acceptance of slice reviewsmall for the owed turn after a move:
//!
//! - C1: a long group of open ids is cut. The turn says how many more there are
//!   and which command lists them;
//! - C2: a blank journal line is skipped by every reader of the owed turn;
//! - C3: a stop and a resume give the seat a new pane under the same launch. The
//!   owed turn is then sent, or it ends with one owner line. It never waits
//!   without a word.

use super::super::super::{
    AGENT_ADVICE, AGENT_GROUP, OPENED_ADVICE, OPENED_GROUP, OTHER, OWNER_ADVICE, OWNER_GROUP,
    RELAY_ADVICE, RELAY_GROUP, await_carried_continuation, continuation_turn, continuing_seat,
    group_line, owner_asks, peer_half, role_half, seat_opens, worker_half, worker_opens,
};
use super::{
    ANSWERED, CARRIED, COPIED, COPY_KEYS, DONE_ACTION, INSIDE, LOST, NOTICE_ACTION, Night, Play,
    SOURCE, TRUST_KEYS, Timestamp, UNLISTED, failed_at_the_question, one_failed_look, rebind,
};

// ---- C1: the cap of each group ---------------------------------------------

/// How many ids each group holds, and the most that its line may name. The
/// driver picks the cap: any number that still names a small group whole.
const MANY: usize = 40;
const MOST: usize = 20;
const FEWEST: usize = 4;

/// The ids of one group, in journal order.
fn ids(group: u8) -> Vec<String> {
    (0..MANY)
        .map(|n| format!("ae-20260925T1{group}00{n:02}Z-0000{group}{n:03x}"))
        .collect()
}

/// The line of `head` names a run of `all` from one end of it, in journal order,
/// and says `<n> more` for the rest. `list` is the command that shows the rest.
/// The advice still ends the line.
fn assert_cut(turn: &str, head: &str, all: &[String], advice: &str, list: Option<&str>) {
    let line = group_line(turn, head).unwrap_or_else(|| panic!("no {head:?} in: {turn}"));
    assert!(line.ends_with(advice), "{head:?}: {line}");
    let words: Vec<&str> = line
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| !word.is_empty())
        .collect();
    let shown: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| ae::tracked::is_request_id(word))
        .collect();
    assert!(
        (FEWEST..=MOST).contains(&shown.len()),
        "{head:?} names {} ids: {line}",
        shown.len()
    );
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    assert!(
        all.starts_with(&shown) || all.ends_with(&shown),
        "{head:?} names no run of its ids: {line}"
    );
    let more: Vec<usize> = words
        .windows(2)
        .filter(|pair| pair[1] == "more")
        .filter_map(|pair| pair[0].parse().ok())
        .collect();
    assert_eq!(more, [all.len() - shown.len()], "{head:?}: {line}");
    if let Some(list) = list {
        assert!(line.contains(list), "{head:?} names no {list:?}: {line}");
    }
}

/// The relays of a group have no listing command of their own today, so the
/// test asks only for their cap and their count.
#[test]
fn reviewsmall_a_long_group_of_open_ids_is_cut_and_says_how_to_list_the_rest() {
    let seat = continuing_seat("rscap");
    let [owner, agent, opened, relays] = [1, 2, 3, 4].map(ids);
    for id in &owner {
        owner_asks(&seat, "console:local", id);
    }
    for id in &agent {
        worker_opens(&seat, "ask", id);
    }
    for id in &opened {
        seat_opens(&seat, "ask", id, &worker_half(&seat, "target"));
    }
    for id in &relays {
        seat.append(&format!(
            r#"{{"ts":"{}",{},"action":"relay-attempt",{},"ref":"{id}","relay_mode":"interim"}}"#,
            Timestamp::now(),
            role_half(&seat, "actor"),
            peer_half("live", OTHER),
        ));
    }
    await_carried_continuation(&seat);
    let turn = continuation_turn(&seat);
    for (head, all, advice, list) in [
        (OWNER_GROUP, &owner, OWNER_ADVICE, Some("requests inbox")),
        (AGENT_GROUP, &agent, AGENT_ADVICE, Some("requests inbox")),
        (OPENED_GROUP, &opened, OPENED_ADVICE, Some("requests mine")),
        (RELAY_GROUP, &relays, RELAY_ADVICE, None),
    ] {
        assert_cut(&turn, head, all, advice, list);
    }
}

/// A group that fits is named whole, and its line speaks of no more.
#[test]
fn reviewsmall_a_short_group_of_open_ids_is_named_whole() {
    let seat = continuing_seat("rsfits");
    let few: Vec<String> = ids(1).into_iter().take(FEWEST).collect();
    for id in &few {
        owner_asks(&seat, "console:local", id);
    }
    await_carried_continuation(&seat);
    let turn = continuation_turn(&seat);
    let line = group_line(&turn, OWNER_GROUP).unwrap_or_else(|| panic!("no group: {turn}"));
    assert_eq!(line, format!("{}. {OWNER_ADVICE}", few.join(", ")));
}

// ---- C2: a blank journal line ----------------------------------------------

/// Lines without a record come into the journal while the late done and its turn
/// are owed. They are no damage, so the move is completed as without them.
#[test]
fn reviewsmall_blank_journal_lines_hold_neither_the_late_done_nor_the_turn() {
    let night = failed_at_the_question("rsblank", UNLISTED, SOURCE, INSIDE);
    for blank in ["", "   ", " \t "] {
        night.seat.append(blank);
    }
    let mut watch = night.watch("rs-blank");
    night.until(&mut watch, "the continued copy", || night.continued());
    watch.steps.steps(3);
    night.assert_completed_late(SOURCE);
}

// ---- C3: a new pane after a stop and a resume ------------------------------

/// The seat comes back as `ae stop` and a resume leave it: the same launch in a
/// new pane, and Claude opened on the copy. With `recorded`, Claude's own record
/// proves the new start.
fn resume_in_a_new_pane(night: &mut Night, recorded: bool) {
    let old = night.seat.rig.main_pane.clone();
    let launch = night.seat.rig.meta_row("launch_id.main");
    let pane = night.seat.rig.new_pane("main", night.seat.name);
    assert_ne!(pane, old);
    let rig = &mut night.seat.rig;
    assert!(rig.tmux(&["kill-pane", "-t", &old]).0, "the old pane ends");
    rig.main_pane.clone_from(&pane);
    rebind(rig, "main_pane", &pane);
    night.start_on_the_copy(None, recorded);
    assert_eq!(night.seat.rig.meta_row("launch_id.main"), launch);
}

/// The turns that ae recorded for the seat, and the owner lines that name its
/// new pane.
fn endings(night: &Night) -> (usize, usize) {
    let turns = night.seat.records(NOTICE_ACTION).len();
    (turns, night.owner_lines_after_the_reservation())
}

/// Exactly one ending comes, and no later cycle adds another one.
fn ends_once(night: &Night, channel: &str) -> (usize, usize) {
    let mut watch = night.watch(channel);
    night.until(&mut watch, "the turn or the owner line", || {
        endings(night) != (0, 0)
    });
    watch.steps.steps(4);
    let ending = endings(night);
    let report = night.report();
    assert!(
        matches!(ending, (1, 0) | (0, 1)),
        "one ending, not {ending:?}: {report}"
    );
    assert_eq!(night.turns(), ending.0, "{report}");
    assert_eq!(night.count("account-copy-reserved"), 1, "{report}");
    ending
}

/// The leg answered and proved the copy. The session stopped before the turn.
#[test]
fn reviewsmall_a_proven_copy_in_a_new_pane_ends_with_one_turn_or_one_owner_line() {
    let play = Play {
        stages: "account,confirm,ready",
        ..ANSWERED
    };
    let mut night = Night::moved("rspane", play);
    let report = night.report();
    assert_eq!(night.count("account-copy"), 1, "{report}");
    let conversation = night.seat.rig.meta_row("harness_session.main");
    assert_eq!(conversation, COPIED, "{report}");
    assert_eq!(endings(&night), (0, 0), "the turn is still owed: {report}");

    resume_in_a_new_pane(&mut night, true);
    ends_once(&night, "rs-pane");
    let report = night.report();
    assert_eq!(night.keys(), COPY_KEYS, "{report}");
    assert_eq!(night.seat.records(DONE_ACTION).len(), 1, "{report}");
    let conversation = night.seat.rig.meta_row("harness_session.main");
    assert_eq!(conversation, COPIED, "{report}");
}

/// The copy was never proven. No turn may go out in the new pane, so the owner
/// is told once, with the pane where the seat now is.
#[test]
fn reviewsmall_an_unproven_copy_in_a_new_pane_ends_with_one_owner_line() {
    let mut night = Night::moved("rspaneno", LOST);
    let mut watch = night.watch("rs-paneno");
    one_failed_look(&night, &mut watch);
    drop(watch);

    resume_in_a_new_pane(&mut night, false);
    let ending = ends_once(&night, "rs-paneno-b");
    let report = night.report();
    assert_eq!(ending, (0, 1), "{report}");
    assert_eq!(night.keys(), format!("{TRUST_KEYS}{COPY_KEYS}"), "{report}");
    let conversation = night.seat.rig.meta_row("harness_session.main");
    assert_eq!(conversation, CARRIED, "{report}");
}
