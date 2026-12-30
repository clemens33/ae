//! Acceptance cases: a prompt that the watchdog named before the last launch
//! of the session is no `NEEDS YOU` card (h43).
//!
//! The watchdog of a new launch never clears such a prompt, because it reads a
//! raise from before the launch as past. So the lane must read it as past too.
//! Every case goes through [`super::Console`], the one read the chat, the app
//! and the web share, and writes the launch time into the session's own meta.

use std::fmt::Write as _;
use std::fs;

use super::lane::{Item, Kind};
use super::tests::Rig;

/// 2026-09-30T06:00:00Z, the second at which `lead` was held at its prompt.
const NAMED: i64 = 1_790_748_000;
const LEAD: &str = r#"{"ts":"2026-09-30T06:00:00Z","actor":"watchdog","action":"human-prompt","target":"lead","actor_session":"s","summary":"Trust this folder?"}"#;
/// The watchdog reads the pane of `lead` clear in that same second.
const CLEARED: &str = r#"{"ts":"2026-09-30T06:00:00Z","actor":"watchdog","action":"human-prompt-cleared","target":"lead","actor_session":"s","summary":"the human-only prompt is gone from the pane"}"#;
/// `colead`, held ten minutes later.
const COLEAD: &str = r#"{"ts":"2026-09-30T06:10:00Z","actor":"watchdog","action":"human-prompt","target":"colead","actor_session":"s","summary":"Pick a theme"}"#;
/// A question `lead` asked one minute before its prompt.
const ASKED: &str = r#"{"ts":"2026-09-30T05:59:00Z","actor":"lead","action":"state","ref":"waiting-user","summary":"Which one?"}"#;

/// A lead pair with `journal`, and the meta its launches start from.
fn pair(tag: &str, journal: &[&str]) -> (Rig, String) {
    let rig = Rig::new(tag);
    let bytes = crate::meta::read_bytes(&rig.0.join("s")).expect("meta");
    let text = String::from_utf8(bytes).expect("utf-8 meta");
    let base = format!("{text}seat.worker.0=colead\nagent_bin.worker.0=claude\n");
    fs::write(rig.0.join("s/events.jsonl"), journal.join("\n") + "\n").expect("journal");
    (rig, base)
}

/// Write the meta as a launch leaves it: `base` and the launch's own `rows`.
fn launched(rig: &Rig, base: &str, rows: &[(&str, i64)]) {
    let mut meta = base.to_owned();
    for (key, epoch) in rows {
        writeln!(meta, "{key}={epoch}").expect("a String takes the write");
    }
    fs::write(rig.0.join("s/meta"), meta).expect("meta");
}

/// The standing cards that a fresh read of the session draws, in lane order.
fn cards(rig: &Rig) -> Vec<String> {
    let read = rig.console().read().expect("a read");
    let card = |item: &Item| match &item.kind {
        Kind::NeedsYou { seat } => Some(format!("prompt {seat}: {}", item.body)),
        Kind::Card { seat } => Some(format!("asks {seat}: {}", item.body)),
        _ => None,
    };
    read.lane.items.iter().filter_map(card).collect()
}

/// Red at `lane.rs:994`: the last `human-prompt` row of a seat is its card,
/// whatever launch it belongs to.
#[test]
fn a_prompt_named_before_the_last_launch_is_no_card() {
    let (rig, base) = pair("oldprompt", &[LEAD, COLEAD]);
    let lead = "prompt lead: Trust this folder?";
    let colead = "prompt colead: Pick a theme";
    let launches: [(&str, i64, &[&str]); 4] = [
        (
            "both prompts are of this launch",
            NAMED - 1,
            &[lead, colead],
        ),
        ("the launch second still counts", NAMED, &[lead, colead]),
        ("one second later it is past", NAMED + 1, &[colead]),
        ("both prompts are of the last launch", NAMED + 900, &[]),
    ];
    for (what, started, want) in launches {
        launched(&rig, &base, &[("started", started)]);
        assert_eq!(cards(&rig), want, "{what}");
    }
}

/// Red at `lane.rs:994`, for a meta without a `started` row. `ae list` then
/// reads the newest launch time of the configured seats as the launch.
#[test]
fn a_meta_without_a_start_row_takes_the_newest_launch_of_a_configured_seat() {
    type Case<'a> = (&'a str, &'a [(&'a str, i64)], &'a [&'a str]);

    let (rig, base) = pair("oldprompt-times", &[LEAD]);
    let (before, after) = (NAMED - 60, NAMED + 60);
    let main = ("launch_time.main", before);
    let lead = "prompt lead: Trust this folder?";
    let metas: [Case<'_>; 4] = [
        (
            "a spawned worker starts no session",
            &[main, ("launch_time.spawned.0", after)],
            &[lead],
        ),
        (
            "a start row comes before a launch time",
            &[("started", before), ("launch_time.worker.0", after)],
            &[lead],
        ),
        ("a meta without any launch time cuts nothing", &[], &[lead]),
        (
            "the newest launch time decides",
            &[main, ("launch_time.worker.0", after)],
            &[],
        ),
    ];
    for (what, rows, want) in metas {
        launched(&rig, &base, rows);
        assert_eq!(cards(&rig), want, "{what}");
    }
}

/// Red at `lane.rs:994`: the card still stands on the second read, so nothing
/// closes.
#[test]
fn an_open_chat_closes_the_card_when_its_session_starts_again() {
    let (rig, base) = pair("oldprompt-open", &[LEAD]);
    launched(&rig, &base, &[("started", NAMED - 60)]);
    let mut console = rig.console();
    let first = console.pass().expect("the first read");
    assert!(first.contains("NEEDS YOU lead"), "{first}");
    launched(&rig, &base, &[("started", NAMED + 60)]);
    let next = console.pass().expect("the read after the start");
    assert!(next.contains("-- closed: NEEDS YOU lead"), "{next}");
}

/// Green before the repair: a clear since the launch ends a prompt since the
/// launch, so the cut must not stand in place of the clear.
#[test]
fn a_prompt_cleared_in_the_launch_second_is_no_card() {
    let (rig, base) = pair("oldprompt-cleared", &[LEAD, CLEARED]);
    launched(&rig, &base, &[("started", NAMED)]);
    assert!(cards(&rig).is_empty(), "{:?}", cards(&rig));
}

/// Green before the repair: a start answers no question, so the cut must not
/// reach the card of a declaration.
#[test]
fn a_question_asked_before_the_last_launch_still_stands() {
    let (rig, base) = pair("oldprompt-asked", &[ASKED]);
    launched(&rig, &base, &[("started", NAMED + 60)]);
    assert_eq!(cards(&rig), ["asks lead: Which one?"]);
}
