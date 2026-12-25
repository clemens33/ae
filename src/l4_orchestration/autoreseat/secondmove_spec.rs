//! Frozen acceptance of slice secondmove, the fold: a limit of the seat's new
//! start, booked after a completed move whose `alert-cleared` was never written,
//! opens a new episode. Oracle: rulings S1, 3, 4 and 5 of the slice. No scratch
//! state and no process: every input is a parsed journal record.

use super::*;

const SESSION: &str = "aedev";
const T0: i64 = 1_790_000_000;
/// The opener's second, the move's, and the later limit's.
const MOVED: i64 = 700;
const LATER: i64 = 5_000;
const GRACE: u64 = 600;
/// An ordinary seat and the orchestrator main: one rule for both.
const SEATS: [(&str, &str); 2] = [("spawned.3", "builder"), ("main", "orchestrator")];

fn stamp(since: i64) -> Timestamp {
    Timestamp::from_epoch(T0 + since)
}

fn key(since: i64) -> String {
    stamp(since).to_string()
}

/// The seat's `n`-th tool start, spelled as the watchdog proves one.
fn start(slot: &str, n: u32) -> String {
    format!("{slot}:3333333{n}-3333-4333-8333-333333333333:{}", 700 + n)
}

/// A watchdog record of the seat, with `ref` only when `reference` is given.
fn row(agent: &str, since: i64, action: &str, reference: Option<&str>) -> Event {
    let reference = reference.map_or_else(String::new, |value| format!(r#","ref":"{value}""#));
    Event::parse_line(&format!(
        r#"{{"ts":"{}","actor":"{WATCHDOG_ACTOR}","action":"{action}","target":"{agent}"{reference},"summary":"specimen"}}"#,
        stamp(since)
    ))
    .expect("a well-formed specimen")
}

/// The limit of the first start, its attempt, and the move off `left`.
fn moved((slot, agent): (&str, &str), left: &str) -> Vec<Event> {
    vec![
        row(agent, 0, LIMIT_ACTION, Some(&start(slot, 1))),
        row(agent, 600, ATTEMPT_ACTION, Some(&key(0))),
        row(agent, MOVED, DONE_ACTION, Some(left)),
    ]
}

fn fold(events: &[Event], (slot, agent): (&str, &str)) -> Option<Episode> {
    episode(events, SESSION, slot, agent)
}

fn at(events: &[Event], seat: (&str, &str), since: i64) -> Decision {
    let pane = Pane {
        frame: Frame::Clear,
        human_prompt: false,
        client_input: None,
        login: false,
    };
    decide(fold(events, seat).as_ref(), GRACE, &pane, T0 + since)
}

/// S1: another start's limit after the move is a new episode with its own key,
/// grace, attempts and outcome, and the old key closes nothing of it.
#[test]
fn secondmove_a_limit_of_the_new_start_after_a_done_opens_its_own_episode() {
    for seat in SEATS {
        let (slot, agent) = seat;
        let mut events = moved(seat, "sol6x");
        assert_eq!(at(&events, seat, LATER), Decision::Rest, "{agent}: moved");
        events.push(row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))));
        let found = fold(&events, seat).expect("the new episode");
        assert_eq!(found.key, stamp(LATER), "{agent}: its own key");
        assert_eq!(found.reference(), key(LATER), "{agent}");
        assert_eq!(found.trigger, Trigger::Limit, "{agent}");
        assert_eq!(
            (found.attempts, found.rounds, found.open, found.terminal),
            (0, 0, None, None),
            "{agent}: nothing is carried over"
        );
        assert_eq!(
            at(&events, seat, LATER + 599),
            Decision::Wait {
                due_at: T0 + LATER + 600
            },
            "{agent}: its own grace"
        );
        assert_eq!(at(&events, seat, LATER + 600), Decision::Attempt, "{agent}");

        // The same limit named again, and one no start is proven for, join it.
        events.push(row(agent, LATER + 60, LIMIT_ACTION, Some(&start(slot, 2))));
        events.push(row(agent, LATER + 90, LIMIT_ACTION, None));
        // A late closing of the finished episode is not this one's.
        events.push(row(agent, LATER + 95, FAILED_ACTION, Some(&key(0))));
        assert_eq!(
            fold(&events, seat),
            Some(found),
            "{agent}: one episode, untouched"
        );

        events.push(row(agent, LATER + 600, ATTEMPT_ACTION, Some(&key(LATER))));
        assert_eq!(
            at(&events, seat, LATER + 601),
            Decision::InFlight,
            "{agent}"
        );
        events.push(row(agent, LATER + 650, DONE_ACTION, Some("opus55x")));
        let done = fold(&events, seat).expect("the second move");
        assert_eq!(
            (done.key, done.attempts, done.terminal),
            (stamp(LATER), 1, Some(Outcome::Done)),
            "{agent}"
        );
        assert_eq!(at(&events, seat, LATER + 90_000), Decision::Rest, "{agent}");
    }
}

/// S1 has two sides: the opener may name no start (an older journal, a start the
/// table did not prove). A proven start still differs from none.
#[test]
fn secondmove_an_opener_without_a_start_does_not_hide_the_new_start() {
    for seat in SEATS {
        let (slot, agent) = seat;
        let mut events = moved(seat, "sol6x");
        events[0] = row(agent, 0, LIMIT_ACTION, None);
        events.push(row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))));
        let found = fold(&events, seat).expect("the new episode");
        assert_eq!((found.key, found.terminal), (stamp(LATER), None), "{agent}");
    }
}

/// S1 and ruling 2: the old start named again, no start, and a `ref` that is no
/// start leave the finished episode as it is, so no second move starts.
#[test]
fn secondmove_only_a_valid_other_start_opens_after_a_done() {
    for seat in SEATS {
        let (slot, agent) = seat;
        let events = moved(seat, "sol6x");
        let finished = fold(&events, seat);
        assert_eq!(
            finished.as_ref().and_then(|found| found.terminal),
            Some(Outcome::Done)
        );
        let (old, new) = (start(slot, 1), start(slot, 2));
        let (launch, _) = new.rsplit_once(':').expect("a start key");
        let (no_pid, zero, signed) = (
            launch.to_owned(),
            format!("{launch}:0"),
            format!("{launch}:+7"),
        );
        // Well formed, but another seat's start; and a start with no launch id.
        let (foreign, no_launch) = (start("spawned.9", 2), format!("{slot}::702"));
        let stamp_ref = key(LATER);
        for reference in [
            None,
            Some(""),
            Some(old.as_str()),
            Some("sol6x"),
            Some(stamp_ref.as_str()),
            Some(no_pid.as_str()),
            Some(zero.as_str()),
            Some(signed.as_str()),
            Some(foreign.as_str()),
            Some(no_launch.as_str()),
        ] {
            let mut again = events.clone();
            again.push(row(agent, LATER, LIMIT_ACTION, reference));
            assert_eq!(fold(&again, seat), finished, "{agent}: {reference:?}");
            assert_eq!(
                at(&again, seat, LATER + 90_000),
                Decision::Rest,
                "{agent}: {reference:?}"
            );
        }
    }
}

/// Ruling 3: an episode that no move completed keeps its attempts, rounds and
/// cooldown whatever start a later limit names, so no loop of moves can start.
#[test]
fn secondmove_another_start_resets_nothing_of_an_episode_that_is_not_done() {
    let round = |agent: &str, from: i64, action: &str| {
        [
            row(agent, from, ATTEMPT_ACTION, Some(&key(0))),
            row(agent, from + 30, action, Some(&key(0))),
        ]
    };
    for seat in SEATS {
        let (slot, agent) = seat;
        let opener = row(agent, 0, LIMIT_ACTION, Some(&start(slot, 1)));
        let rounds = |action: &str, count: i64| {
            let mut events = vec![opener.clone()];
            for at in 0..count {
                events.extend(round(agent, 600 + at * 2_000, action));
            }
            events
        };
        let mut flying = vec![opener.clone()];
        flying.push(row(agent, 600, ATTEMPT_ACTION, Some(&key(0))));
        for (label, events) in [
            ("waiting", vec![opener.clone()]),
            ("in flight", flying),
            ("held", rounds(HELD_ACTION, 1)),
            ("refused once", rounds(REFUSED_ACTION, 1)),
            ("failed once", rounds(FAILED_ACTION, 1)),
            ("failed twice", rounds(FAILED_ACTION, 2)),
            ("gave up", rounds(FAILED_ACTION, 3)),
        ] {
            let mut again = events.clone();
            again.push(row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))));
            assert_eq!(fold(&again, seat), fold(&events, seat), "{agent}: {label}");
        }
        // The limits themselves, by number: 30 minutes between two rounds, and
        // nothing after the third.
        let mut once = rounds(FAILED_ACTION, 1);
        once.push(row(agent, 700, LIMIT_ACTION, Some(&start(slot, 2))));
        assert_eq!(at(&once, seat, 630 + 1_799), Decision::Rest, "{agent}");
        assert_eq!(at(&once, seat, 630 + 1_800), Decision::Attempt, "{agent}");
        let mut spent = rounds(FAILED_ACTION, 3);
        spent.push(row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))));
        assert_eq!(at(&spent, seat, LATER + 900_000), Decision::Rest, "{agent}");
    }
}

/// S1 asks for a move that completed, however late: a done that follows a failed
/// closing is final, and the next start's limit opens anew with a fresh count.
#[test]
fn secondmove_a_done_after_a_failed_closing_is_a_completed_move_too() {
    for seat in SEATS {
        let (slot, agent) = seat;
        let events = [
            row(agent, 0, LIMIT_ACTION, Some(&start(slot, 1))),
            row(agent, 600, ATTEMPT_ACTION, Some(&key(0))),
            row(agent, 780, FAILED_ACTION, Some(&key(0))),
            row(agent, 790, DONE_ACTION, Some("sol6x")),
            row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))),
        ];
        let found = fold(&events, seat).expect("the new episode");
        assert_eq!(
            (found.key, found.attempts, found.rounds, found.terminal),
            (stamp(LATER), 0, 0, None),
            "{agent}"
        );
    }
}

/// Ruling 4, a control: after the second move the seat still remembers both
/// profiles that it left, each on a limit, so the chooser may refuse both.
#[test]
fn secondmove_both_profiles_left_on_a_limit_stay_remembered() {
    for seat in SEATS {
        let (slot, agent) = seat;
        let mut events = moved(seat, "sol6x");
        events.extend([
            row(agent, LATER, LIMIT_ACTION, Some(&start(slot, 2))),
            row(agent, LATER + 600, ATTEMPT_ACTION, Some(&key(LATER))),
            row(agent, LATER + 650, DONE_ACTION, Some("opus55x")),
        ]);
        assert_eq!(
            left_profiles(&events, SESSION, slot, agent),
            [
                ("sol6x".to_owned(), stamp(MOVED)),
                ("opus55x".to_owned(), stamp(LATER + 650)),
            ],
            "{agent}"
        );
        assert!(left_on_headroom(&events, SESSION, slot, agent).is_empty());
    }
}
