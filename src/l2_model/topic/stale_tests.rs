use super::{Facts, MAX_LINES, MOVING_STALE_SECS, Rule, Stale, section, stale};
use crate::time::Timestamp;
use crate::topic::{Source, cards};
use std::collections::BTreeSet;

const NOW: i64 = 1_800_000_000;

/// One memo of `rows`: the age in seconds, or `None` for a damaged time, the
/// slug and the text.
fn memo(rows: &[(Option<i64>, &str, &str)]) -> Vec<Source> {
    use std::fmt::Write as _;
    let mut memo = String::new();
    for (age, slug, text) in rows {
        let at = age.map_or_else(
            || "not-a-time".to_owned(),
            |age| Timestamp::from_epoch(NOW - age).to_string(),
        );
        writeln!(memo, "{at}\tlead\ttopic-{slug}\t{text}").unwrap();
    }
    vec![Source {
        session: "orch".to_owned(),
        uuid: String::new(),
        incarnation: 0,
        memo: memo.into_bytes(),
    }]
}

fn facts(others_done: bool, decided: Option<&[&str]>) -> Facts {
    Facts {
        now: Timestamp::from_epoch(NOW),
        others_done,
        decided: decided.map(|slugs| slugs.iter().map(|slug| (*slug).to_owned()).collect()),
    }
}

fn judged(rows: &[(Option<i64>, &str, &str)], facts: &Facts) -> Vec<(String, Rule)> {
    stale(&cards(&memo(rows)), facts)
        .into_iter()
        .map(|row| (row.slug, row.rule))
        .collect()
}

fn row(slug: &str, rule: Rule) -> (String, Rule) {
    (slug.to_owned(), rule)
}

#[test]
fn the_age_limit_is_six_hours_and_strict() {
    assert_eq!(MOVING_STALE_SECS, 21_600);
    let rows = [
        (Some(21_600), "at-limit", "state: moving"),
        (Some(21_601), "past-limit", "state: moving"),
        (Some(-60), "future", "state: moving"),
        (None, "no-time", "state: moving"),
    ];
    assert_eq!(
        judged(&rows, &facts(false, Some(&[]))),
        [
            row("no-time", Rule::NoUpdate),
            row("past-limit", Rule::NoUpdate)
        ]
    );
}

#[test]
fn done_seats_flag_only_moving_topics_the_age_rule_did_not_name() {
    let rows = [
        (Some(60), "young", "state: moving"),
        (Some(30_000), "old", "state: moving"),
        (Some(30_000), "asleep", "state: quiet"),
        (Some(30_000), "put-off", "state: parked"),
        (Some(30_000), "ended", "state: closed"),
    ];
    assert_eq!(
        judged(&rows, &facts(true, Some(&[]))),
        [row("old", Rule::NoUpdate), row("young", Rule::SeatsDone)]
    );
}

#[test]
fn a_needs_topic_is_stale_only_under_a_board_that_proves_no_decide_item() {
    let rows = [
        (Some(60), "asked", "state: needs"),
        (Some(60), "forgotten", "state: needs"),
    ];
    assert_eq!(
        judged(&rows, &facts(true, Some(&["asked"]))),
        [row("forgotten", Rule::NoDecide)]
    );
    assert!(judged(&rows, &facts(true, None)).is_empty());
}

#[test]
fn equal_ages_order_by_slug() {
    let rows = [
        (Some(30_000), "b", "state: moving"),
        (Some(30_000), "a", "state: moving"),
        (Some(40_000), "c", "state: moving"),
    ];
    let names: Vec<String> = judged(&rows, &facts(false, None))
        .into_iter()
        .map(|(slug, _)| slug)
        .collect();
    assert_eq!(names, ["c", "a", "b"]);
}

#[test]
fn the_section_counts_only_the_topics_it_does_not_name() {
    let rows = |count: usize| -> Vec<Stale> {
        (0..count)
            .map(|at| Stale {
                slug: format!("t{at}"),
                rule: Rule::NoUpdate,
                age_secs: Some(25_200),
            })
            .collect()
    };
    assert_eq!(section(&[], &[]), None);
    let full = section(&rows(MAX_LINES), &[]).unwrap();
    assert_eq!(full.lines().count(), 6, "{full}");
    let over = section(&rows(MAX_LINES + 2), &[]).unwrap();
    assert_eq!(over.lines().count(), 7, "{over}");
    assert_eq!(over.lines().last(), Some("  and 2 more"));
}

#[test]
fn the_section_names_the_rule_the_age_and_what_is_unknown() {
    let rows = [
        Stale {
            slug: "a".to_owned(),
            rule: Rule::NoUpdate,
            age_secs: None,
        },
        Stale {
            slug: "b".to_owned(),
            rule: Rule::SeatsDone,
            age_secs: Some(600),
        },
        Stale {
            slug: "c".to_owned(),
            rule: Rule::NoDecide,
            age_secs: Some(7_200),
        },
    ];
    let unknown = ["board: damaged".to_owned(), "2 more".to_owned()];
    assert_eq!(
        section(&rows, &unknown).unwrap(),
        "STALE TOPICS\n  \
         a: moving, no update for over 6 hours, age unknown\n  \
         b: moving, but every other seat is done, age 10m\n  \
         c: needs, but no DECIDE item on the desk, age 2h\n\
         topics: unknown (board: damaged; 2 more)"
    );
    assert_eq!(
        section(&[], &unknown[..1]).unwrap(),
        "topics: unknown (board: damaged)"
    );
}

#[test]
fn a_decided_slug_is_matched_whole() {
    let facts = Facts {
        decided: Some(BTreeSet::from(["ship-it".to_owned()])),
        ..facts(false, None)
    };
    assert_eq!(
        judged(&[(Some(60), "ship", "state: needs")], &facts),
        [row("ship", Rule::NoDecide)]
    );
}
