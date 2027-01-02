use std::collections::{BTreeMap, BTreeSet};

use super::{
    Direction, Item, MAX_LINES, SeatKind, Sight, Sighting, Waiting, block, current, parse_item,
    request, seat, standing, turn_hash,
};

fn set(items: &[Option<String>]) -> BTreeSet<String> {
    items.iter().flatten().cloned().collect()
}

fn waiting(session: &str, agent: &str, reason: &str) -> Option<String> {
    seat(session, agent, SeatKind::WaitingUser, reason)
}

fn to_owner(session: &str, id: &str) -> Option<String> {
    request(session, id, Direction::ToOwner)
}

#[test]
fn every_built_item_parses_back_to_what_built_it() {
    let built = waiting("aedev", "lead", "Pick a window").expect("a seat item");
    assert!(matches!(
        parse_item(&built),
        Some(Item::Seat {
            session: "aedev",
            agent: "lead",
            kind: SeatKind::WaitingUser,
            ..
        })
    ));
    let done = seat("aedev", "w1", SeatKind::Done, "ignored").expect("a done item");
    assert_eq!(
        done,
        seat("aedev", "w1", SeatKind::Done, "another").expect("a done item"),
        "a done seat carries no reason"
    );
    let asked = request(
        "gta-ops",
        "ae-20261208T134715Z-f025b1cd",
        Direction::FromOwner,
    )
    .expect("a request item");
    assert_eq!(
        parse_item(&asked),
        Some(Item::Request {
            session: "gta-ops",
            id: "ae-20261208T134715Z-f025b1cd",
            direction: Direction::FromOwner,
        })
    );
}

#[test]
fn names_and_stored_keys_outside_the_built_shapes_are_refused() {
    assert_eq!(waiting("bad name", "lead", "x"), None);
    assert_eq!(waiting("aedev", "lead\nNEEDS YOU", "x"), None);
    assert_eq!(to_owner("aedev", "ae-1 opened"), None);
    assert_eq!(seat(&"s".repeat(129), "lead", SeatKind::Done, ""), None);
    for key in [
        "",
        "seat\u{1f}aedev\u{1f}lead\u{1f}done",
        "seat\u{1f}aedev\u{1f}lead\u{1f}done\u{1f}0123456789abcdef",
        "seat\u{1f}aedev\u{1f}lead\u{1f}blocked\u{1f}",
        "seat\u{1f}aedev\u{1f}lead\u{1f}blocked\u{1f}0123456789abcdeg",
        "seat\u{1f}aedev\u{1f}lead\u{1f}waiting-user\u{1f}0123456789abcdeZ",
        "seat\u{1f}aedev\u{1f}lead\u{1f}waiting-user\u{1f}0123456789abcde",
        "seat\u{1f}aedev\u{1f}lead\u{1f}working\u{1f}",
        "req\u{1f}aedev\u{1f}ae-1\u{1f}sideways",
        "req\u{1f}aedev\u{1f}ae 1\u{1f}to-owner",
        "req\u{1f}bad name\u{1f}ae-1\u{1f}from-owner",
        "req\u{1f}aedev\u{1f}ae-1\u{1f}to-owner\u{1f}",
        "note\u{1f}aedev\u{1f}x",
    ] {
        assert_eq!(parse_item(key), None, "{key:?}");
    }
}

#[test]
fn a_new_question_on_the_same_seat_is_a_new_fact() {
    assert_ne!(
        waiting("aedev", "lead", "Pick window A"),
        waiting("aedev", "lead", "Pick window B")
    );
    assert_eq!(
        waiting("aedev", "lead", "Pick window A"),
        waiting("aedev", "lead", "Pick window A")
    );
}

#[test]
fn an_unchanged_set_has_no_block_and_a_first_turn_tells_every_item() {
    let now = set(&[waiting("aedev", "lead", "q"), to_owner("aedev", "ae-1")]);
    assert_eq!(block(Some(&now), &now), None);
    assert_eq!(block(None, &BTreeSet::new()), None);
    let first = block(None, &now).expect("a first block");
    assert_eq!(
        first,
        "⟦ae:changes 2⟧\naedev:lead entered waiting-user\nrequest ae-1 from aedev to the owner opened"
    );
}

#[test]
fn entries_exits_and_requests_read_in_their_order() {
    let before = set(&[
        seat("aedev", "w1", SeatKind::Done, ""),
        seat("aedev", "colead", SeatKind::Blocked, "gate"),
        request("gta-ops", "ae-2", Direction::FromOwner),
    ]);
    let now = set(&[
        seat("aedev", "w2", SeatKind::Done, ""),
        seat("aedev", "w3", SeatKind::Ceiling, ""),
        to_owner("aedev", "ae-3"),
        request("gta-ops", "ae-4", Direction::FromOwner),
    ]);
    let shown = block(Some(&before), &now).expect("a change block");
    assert_eq!(
        shown,
        [
            "⟦ae:changes 7⟧",
            "aedev:w3 entered waiting-agent past its ceiling",
            "request ae-3 from aedev to the owner opened",
            "request ae-4 from the owner to gta-ops opened",
            "aedev:colead left blocked",
            "request ae-2 from the owner to gta-ops closed",
            "aedev:w1 left done",
            "aedev:w2 entered done",
        ]
        .join("\n")
    );
}

#[test]
fn the_rest_past_the_cap_names_its_sessions_or_the_whole_fleet() {
    let few: BTreeSet<String> = (0..MAX_LINES + 2)
        .filter_map(|n| {
            to_owner(
                if n % 2 == 0 { "beta" } else { "alpha" },
                &format!("ae-{n:02}"),
            )
        })
        .collect();
    let shown = block(None, &few).expect("a change block");
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), 1 + MAX_LINES + 1, "{shown}");
    assert_eq!(lines[0], format!("⟦ae:changes {}⟧", MAX_LINES + 2));
    assert_eq!(
        lines[MAX_LINES + 1],
        "+2 more in beta: run `ae brief <session>` for each and reconcile"
    );

    let many: BTreeSet<String> = (0..MAX_LINES + 7)
        .filter_map(|n| to_owner(&format!("s{n:02}"), "ae-1"))
        .collect();
    let shown = block(None, &many).expect("a change block");
    assert_eq!(
        shown.lines().last(),
        Some(
            "+7 more in s08, s09, s10, s11, s12, s13 and 1 other sessions: run `ae brief --all` \
             and reconcile"
        )
    );
}

#[test]
fn lost_evidence_keeps_the_told_items_and_a_stopped_session_drops_them() {
    let told = set(&[
        waiting("kept", "lead", "q"),
        waiting("stopped", "lead", "q"),
        waiting("unlisted", "lead", "q"),
        waiting("fresh", "lead", "old"),
    ]);
    let sights = BTreeMap::from([
        ("kept".to_owned(), Sight::Carry),
        ("stopped".to_owned(), Sight::Gone),
        (
            "fresh".to_owned(),
            Sight::Fresh(set(&[waiting("fresh", "lead", "new")])),
        ),
    ]);
    let complete = current(Some(&told), &sights, true);
    assert_eq!(
        complete,
        set(&[
            waiting("kept", "lead", "q"),
            waiting("fresh", "lead", "new")
        ])
    );
    let partial = current(Some(&told), &sights, false);
    assert_eq!(
        partial,
        set(&[
            waiting("kept", "lead", "q"),
            waiting("unlisted", "lead", "q"),
            waiting("fresh", "lead", "new"),
        ])
    );
    assert_eq!(
        current(None, &sights, false),
        set(&[waiting("fresh", "lead", "new")])
    );
}

#[test]
fn a_told_pulse_books_the_same_hash_as_a_plain_turn_and_a_pending_one_does_not() {
    let plain = "0123456789abcdeffedcba9876543210";
    let told = set(&[waiting("aedev", "lead", "q")]);
    let same = Sighting {
        told: Some(told.clone()),
        now: told.clone(),
        retired: BTreeSet::new(),
    };
    assert!(!same.pending());
    assert_eq!(same.pulse_hash(plain), same.plain_hash(plain));
    assert_ne!(same.pulse_hash(plain), plain, "the set is folded in");

    let moved = Sighting {
        told: Some(told),
        now: BTreeSet::new(),
        retired: BTreeSet::new(),
    };
    assert!(moved.pending());
    assert_ne!(moved.pulse_hash(plain), moved.plain_hash(plain));
    for hash in [moved.pulse_hash(plain), moved.plain_hash(plain)] {
        assert_eq!(&hash[16..], &plain[16..], "the NEEDS YOU half stays");
    }

    let never = Sighting {
        told: None,
        now: BTreeSet::new(),
        retired: BTreeSet::new(),
    };
    assert!(!never.pending(), "an empty first read has nothing to tell");
    assert_eq!(never.block(), None);
    assert_eq!(turn_hash("short", &BTreeSet::new()), "short");
}

#[test]
fn a_large_set_is_read_whole_and_reads_back_from_the_checkpoint() {
    let sights: BTreeMap<String, Sight> = (0..600)
        .map(|n| {
            let session = format!("s{n:04}");
            let items = set(&[waiting(&session, "lead", "q")]);
            (session, Sight::Fresh(items))
        })
        .collect();
    let whole: BTreeSet<String> = sights
        .values()
        .flat_map(|sight| match sight {
            Sight::Fresh(items) => items.clone(),
            _ => BTreeSet::new(),
        })
        .collect();
    let now = current(None, &sights, true);
    assert_eq!(now.len(), 600, "no fact is dropped");
    assert_eq!(now, whole);
    let stored = crate::watchdog_state::State {
        pulse_surfaced: Some(now.clone()),
        ..crate::watchdog_state::State::default()
    };
    let read = crate::watchdog_state::State::parse(&stored.render()).expect("a state document");
    assert_eq!(
        read.pulse_surfaced.as_ref(),
        Some(&now),
        "the reader keeps it"
    );
    let again = Sighting::read(read.pulse_surfaced, &sights, true);
    assert!(!again.pending(), "a told backlog is not told again");
}

#[test]
fn an_ended_session_retires_its_items_without_a_change_line() {
    let id = "ae-20261208T134715Z-f025b1cd";
    let told = set(&[
        waiting("stopped", "lead", "q"),
        waiting("removed", "w1", "q"),
        waiting("live", "lead", "q"),
    ]);
    let sights = BTreeMap::from([
        ("stopped".to_owned(), Sight::Gone),
        (
            "live".to_owned(),
            Sight::Fresh(set(&[waiting("live", "lead", "q"), to_owner("live", id)])),
        ),
    ]);
    let sighting = Sighting::read(Some(told.clone()), &sights, true);
    assert_eq!(
        sighting.retired,
        set(&[
            waiting("stopped", "lead", "q"),
            waiting("removed", "w1", "q")
        ])
    );
    assert_eq!(
        sighting.now,
        set(&[waiting("live", "lead", "q"), to_owner("live", id)])
    );
    assert!(sighting.pending());
    let block = sighting.block().expect("the new request is told");
    assert_eq!(
        block,
        format!("⟦ae:changes 1⟧\nrequest {id} from live to the owner opened")
    );

    let quiet = BTreeMap::from([
        ("stopped".to_owned(), Sight::Gone),
        (
            "live".to_owned(),
            Sight::Fresh(set(&[waiting("live", "lead", "q")])),
        ),
    ]);
    let only_ended = Sighting::read(Some(told.clone()), &quiet, true);
    assert!(
        only_ended.pending(),
        "an ending alone still moves the stored set"
    );
    assert_eq!(only_ended.block(), None, "but tells no change line");

    // The turn stores the set read now, so the fact the session brings back
    // is told again as a new entry.
    let back = BTreeMap::from([
        (
            "stopped".to_owned(),
            Sight::Fresh(set(&[waiting("stopped", "lead", "q")])),
        ),
        (
            "live".to_owned(),
            Sight::Fresh(set(&[waiting("live", "lead", "q")])),
        ),
    ]);
    let again = Sighting::read(Some(only_ended.now.clone()), &back, true);
    assert_eq!(
        again.block().as_deref(),
        Some("⟦ae:changes 1⟧\nstopped:lead entered waiting-user")
    );

    let partial = Sighting::read(Some(told), &quiet, false);
    assert_eq!(
        partial.retired,
        set(&[waiting("stopped", "lead", "q")]),
        "an unlisted session of a partial inventory has not ended"
    );
    assert!(
        partial
            .now
            .contains(&waiting("removed", "w1", "q").expect("an item"))
    );
    assert!(partial.pending());
    assert_eq!(partial.block(), None);
}

#[test]
fn rw_a_retiring_relay_is_in_the_retired_set_even_without_own_evidence() {
    use super::{OwnRelays, relay};
    let key = relay("ae-r", "a1b2c3").expect("valid relay key");
    let told = BTreeSet::from([key]);
    let sights = BTreeMap::new();
    let fresh = OwnRelays::Fresh {
        unread: BTreeSet::new(),
        claimed: BTreeSet::new(),
    };
    for own in [fresh, OwnRelays::None] {
        let sight = Sighting::read_with(Some(told.clone()), &sights, false, own);
        assert_eq!(sight.retired, told);
        assert!(sight.now.is_empty());
        assert!(sight.pending());
        assert_eq!(sight.block(), None);
    }
}

#[test]
fn rw_relay_summary_keeps_both_remedies_when_the_cap_mixes_item_types() {
    use super::relay;
    // Incoming owner requests have higher rank, so the relay and a lower-rank
    // outgoing request both land in the omitted tail.
    let now = (0..MAX_LINES)
        .map(|n| to_owner("alpha", &format!("ae-{n}")).expect("request key"))
        .chain([
            relay("ae-r", "a1b2c3").expect("relay key"),
            request("beta", "ae-o", Direction::FromOwner).expect("request key"),
        ])
        .collect();
    let block = block(Some(&BTreeSet::new()), &now).expect("change lines");
    assert_eq!(
        block.lines().last(),
        Some(
            "+2 more in beta: run `ae brief <session>` for each and reconcile; run `ae brief` for unread relays"
        )
    );
}

fn waits_on<'a>(session: &'a str, agent: &'a str, age_secs: Option<i64>) -> Waiting<'a> {
    Waiting {
        session,
        agent,
        age_secs,
    }
}

#[test]
fn the_standing_line_is_exact_at_none_one_the_cap_and_past_it() {
    assert_eq!(standing(&[]), None);
    assert_eq!(
        standing(&[waits_on("aedev", "lead", Some(125))]).as_deref(),
        Some("waiting on you: aedev:lead 2m")
    );
    // A seat is named only when both of its names have the change-line shape.
    assert_eq!(
        standing(&[
            waits_on("bad name", "lead", Some(60)),
            waits_on("web", "bad:agent", Some(60)),
        ]),
        None
    );
    // Exactly the cap: the longest wait first, an unknown age last, ties by name, no count.
    assert_eq!(
        standing(&[
            waits_on("b", "lead", Some(60)),
            waits_on("a", "lead", Some(60)),
            waits_on("c", "lead", None),
            waits_on("a", "colead", Some(600)),
            waits_on("d", "lead", Some(60)),
        ])
        .as_deref(),
        Some("waiting on you: a:colead 10m, a:lead 1m, b:lead 1m, d:lead 1m, c:lead -")
    );
    // Past the cap the rest is counted exactly.
    let seven = [
        waits_on("s", "w1", None),
        waits_on("s", "w2", Some(60)),
        waits_on("s", "w3", Some(120)),
        waits_on("s", "w4", Some(180)),
        waits_on("s", "w5", Some(240)),
        waits_on("s", "w6", Some(300)),
        waits_on("s", "w7", Some(360)),
    ];
    assert_eq!(
        standing(&seven).as_deref(),
        Some("waiting on you: s:w7 6m, s:w6 5m, s:w5 4m, s:w4 3m, s:w3 2m and 2 more")
    );
}

const REPORT_A: &str = "report-20261220T201500Z-0000000a";
const REPORT_B: &str = "report-20261220T201600Z-0000000b";

#[test]
fn a_report_item_round_trips_at_its_longest_and_its_line_names_ids_only() {
    let name = "n".repeat(128);
    let longest = super::report(&name, &name, REPORT_A).expect("the longest names");
    assert_eq!(longest.len(), 297);
    assert!(longest.len() <= super::MAX_ITEM_BYTES);
    assert_eq!(
        parse_item(&longest),
        Some(Item::Report {
            session: &name,
            agent: &name,
            id: REPORT_A,
        })
    );
    assert_eq!(super::report("bad name", "lead", REPORT_A), None);
    assert_eq!(super::report("app", "bad/agent", REPORT_A), None);
    assert_eq!(
        super::report("app", "lead", "ae-20261220T201500Z-0000000a"),
        None
    );
    let sep = super::SEP;
    for key in [
        format!("report{sep}app{sep}lead{sep}report-bad"),
        format!("report{sep}app app{sep}lead{sep}{REPORT_A}"),
        format!("report{sep}app{sep}le/ad{sep}{REPORT_A}"),
        format!("report{sep}app{sep}lead"),
    ] {
        assert_eq!(parse_item(&key), None, "{key:?}");
    }
    let key = super::report("app", "lead", REPORT_A).expect("a report item");
    assert_eq!(
        block(Some(&BTreeSet::new()), &set(&[Some(key.clone())])).as_deref(),
        Some(format!("⟦ae:changes 1⟧\napp:lead reported {REPORT_A}: run ae brief app").as_str())
    );
    assert_eq!(
        block(Some(&set(&[Some(key)])), &BTreeSet::new()),
        None,
        "a report leaves without a line"
    );
}

#[test]
fn a_report_reads_after_the_owner_requests_and_before_the_owner_openings() {
    let now = set(&[
        super::report("app", "lead", REPORT_A),
        to_owner("app", "ae-20261220T201500Z-00000001"),
        request("app", "ae-20261220T201500Z-00000002", Direction::FromOwner),
        waiting("app", "lead", "pick"),
    ]);
    let told = block(Some(&BTreeSet::new()), &now).expect("four entered items");
    let lines: Vec<&str> = told.lines().skip(1).collect();
    let reported = format!("app:lead reported {REPORT_A}: run ae brief app");
    assert_eq!(
        lines,
        [
            "app:lead entered waiting-user",
            "request ae-20261220T201500Z-00000001 from app to the owner opened",
            reported.as_str(),
            "request ae-20261220T201500Z-00000002 from the owner to app opened",
        ]
    );
}

#[test]
fn a_told_report_stays_while_its_row_stands_in_its_own_session() {
    let a = super::report("app", "lead", REPORT_A);
    let b = super::report("app", "lead", REPORT_B);
    let elsewhere = super::report("web", "lead", REPORT_A);
    let told = set(&[a.clone(), b, elsewhere, waiting("app", "lead", "pick")]);
    let standing = BTreeSet::from([REPORT_A]);
    assert_eq!(
        super::kept_reports(Some(&told), "app", &standing),
        set(&[a])
    );
    assert!(super::kept_reports(Some(&told), "app", &BTreeSet::new()).is_empty());
    assert!(super::kept_reports(None, "app", &standing).is_empty());
}

// P1 raw item fixtures exercise the production hostile checkpoint parser on
// the existing API. These tests compile on the old core and fail behaviorally.
const DIALOG_FRAME: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn dialog_item(session: &str, agent: &str, pane: &str, profile: &str, n: u32) -> String {
    let episode = format!("dg-20261222T060000Z-{n:08x}");
    [
        "dialog",
        session,
        agent,
        pane,
        profile,
        "unknown-3",
        DIALOG_FRAME,
        &episode,
    ]
    .join(&super::SEP.to_string())
}

#[test]
fn dialoganswer_metadata_only_line_names_every_field_and_repeats_on_a_new_episode() {
    let first = dialog_item("serving", "scout", "%21", "sol6h", 1);
    let second = dialog_item("serving", "scout", "%21", "sol6h", 2);
    assert!(parse_item(&first).is_some(), "valid durable dialog item");
    let before = BTreeSet::from([first]);
    let now = BTreeSet::from([second]);
    let shown = block(Some(&before), &now).expect("the new episode is a new fact");
    assert_eq!(
        shown,
        format!(
            "⟦ae:changes 1⟧\ndialog: serving:scout pane %21 profile sol6h cause unknown-3 frame {DIALOG_FRAME} episode dg-20261222T060000Z-00000002 — inspect: ae @serving peek scout; hand it to the owner"
        )
    );
    assert_eq!(block(Some(&now), &now), None);
    assert_eq!(block(Some(&now), &BTreeSet::new()), None, "no closing line");
    assert_eq!(
        block(None, &BTreeSet::new()),
        None,
        "a transient episode is absent"
    );
}

#[test]
fn dialoganswer_checkpoint_grammar_accepts_long_valid_items_and_refuses_damaged_items() {
    let session = "s".repeat(128);
    let agent = "a".repeat(128);
    let profile = "p".repeat(96);
    let long = dialog_item(&session, &agent, "%123456789012345", &profile, 1);
    assert!(long.len() > 320 && long.len() <= 512);
    assert!(parse_item(&long).is_some(), "full valid ids fit");
    let valid = dialog_item("s", "a", "%2", "p", 2);
    assert!(parse_item(&valid).is_some());
    for broken in [
        valid.replace("%2", "%"),
        valid.replace("%2", "%1234567890123456"),
        valid.replace("%2", "2"),
        valid.replace("unknown-3", "other"),
        valid.replace(DIALOG_FRAME, "not-a-hash"),
        valid.replace(DIALOG_FRAME, &DIALOG_FRAME.to_uppercase()),
        valid.replace("dg-20261222T060000Z-00000002", "dg-not-an-episode"),
        dialog_item("bad session", "a", "%2", "p", 3),
        dialog_item("s", "a\nforged", "%2", "p", 3),
        dialog_item("s", "a", "%2", "p\nforged", 3),
        format!("{valid}{}", super::SEP),
    ] {
        assert!(parse_item(&broken).is_none(), "damaged item {broken:?}");
    }
}

#[test]
fn dialoganswer_burst_renders_eight_full_dialog_lines_and_counts_the_rest() {
    let mut now = (0..11)
        .map(|n| {
            dialog_item(
                "serving",
                &format!("worker{n:02}"),
                &format!("%{n}"),
                "p",
                n,
            )
        })
        .collect::<BTreeSet<_>>();
    now.extend(waiting("aaa", "other", "ordinary question"));
    let first = block(None, &now).expect("burst visible");
    assert_eq!(
        first
            .lines()
            .filter(|line| line.starts_with("dialog: "))
            .count(),
        8
    );
    assert!(
        first.lines().any(|line| line.starts_with("+4 more")),
        "{first}"
    );
    assert!(
        first
            .lines()
            .filter(|line| line.starts_with("dialog: "))
            .all(|line| {
                line.contains(DIALOG_FRAME) && line.contains("profile p cause unknown-3")
            })
    );
}

/// Kills: a hold on a sighting that has no change line, on a `done` that entered, on a seat of the
/// lead pair, and on a worker that left `done` beside any other change.
#[test]
fn only_workers_that_left_done_are_a_change_that_waits_for_another_turn() {
    use super::{left_done_only, pair_done};
    let done = |agent: &str| seat("work", agent, SeatKind::Done, "");
    let pair = pair_done("work", &[("main", "lead"), ("worker.0", "colead")], true);
    let moved = |told: &[Option<String>], now: &[Option<String>]| {
        let sights = BTreeMap::from([("work".to_owned(), Sight::Fresh(set(now)))]);
        left_done_only(&Sighting::read(Some(set(told)), &sights, true), &pair)
    };
    let (first, second) = (done("w1"), done("w2"));
    let both = [first.clone(), second.clone()];
    assert!(moved(&both, &[]), "two workers left");
    assert!(
        moved(&both, std::slice::from_ref(&second)),
        "one of two left"
    );
    assert!(!moved(&both, &both), "no change line");
    assert!(!moved(&[], &both), "entered");
    assert!(
        !moved(std::slice::from_ref(&first), &[second]),
        "one left, one entered"
    );
    for lead in ["lead", "colead"] {
        assert!(!moved(&[done(lead)], &[]), "{lead} left");
        assert!(
            !moved(&[done(lead), first.clone()], &[]),
            "{lead} and a worker left"
        );
    }
    let asks = waiting("work", "w1", "which one?");
    assert!(
        !moved(&[first], std::slice::from_ref(&asks)),
        "done to waiting-user"
    );
    assert!(!moved(&[asks], &[]), "another state left");
}
