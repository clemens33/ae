//! Acceptance for section caps inside the unchanged 16-item board.
//!
//! Frozen by deskbl-spec against plan v3. Install these bytes unchanged.
//! `desk-record` stays `ae-desk 1`. BACKLOG is not a section of this record.

#![allow(
    clippy::expect_used,
    reason = "failed acceptance fixtures need a label"
)]

use std::fmt::Write as _;

use ae::console::input::{Command, command};
use ae::desk::{encode, parse, parse_input};

const TOTAL: &str = "the active board holds more than 16 items across its five sections";
const STORED_TOTAL: &str = "the board holds more than 16 items";

const RULED: &[(&str, char, usize, &str)] = &[
    (
        "DECIDE",
        'D',
        12,
        "DECIDE holds more than 12 items; park items with desk backlog set first",
    ),
    ("COMING", 'C', 6, "COMING holds more than 6 items"),
    ("RUNNING", 'R', 6, "RUNNING holds more than 6 items"),
    (
        "WAITING ON OTHERS",
        'W',
        6,
        "WAITING ON OTHERS holds more than 6 items",
    ),
    ("LINKS", 'L', 4, "LINKS holds more than 4 items"),
];

fn section_input(heading: &str, letter: char, count: usize) -> String {
    let mut body = format!("{heading}\n");
    for number in 1..=count {
        writeln!(body, "{letter}{number} | a").expect("append item");
    }
    body
}

fn stored_section(letter: char, count: usize) -> String {
    let mut body = String::from("ae-desk 1\nupdated 2026-11-20T08:40:12Z\n");
    for number in 1..=count {
        writeln!(body, "{letter}{number}\titem {number}").expect("append stored item");
    }
    body
}

#[test]
fn a_stored_record_of_the_old_form_still_reads() {
    let sixteen = stored_section('D', 16);
    let desk = parse(sixteen.as_bytes()).expect("16 stored DECIDE items");
    assert_eq!(desk.items.len(), 16);
    assert_eq!(encode(&desk), sixteen.as_bytes());
    assert!(sixteen.starts_with("ae-desk 1\n"));
    let mut over = stored_section('D', 16);
    over.push_str("C1\tone more\n");
    let err = parse(over.as_bytes()).expect_err("stored item 17");
    assert_eq!(err.why, STORED_TOTAL);
    assert!(parse(b"ae-desk 1\nupdated 2026-11-20T08:40:12Z\nB4\tparked\n").is_err());
}

#[test]
fn section_caps_are_d12_c6_r6_w6_l4_and_name_the_limit() {
    for (heading, letter, cap, why) in RULED {
        assert!(
            parse_input(section_input(heading, *letter, *cap).as_bytes()).is_ok(),
            "{heading} at its cap"
        );
        let err = parse_input(section_input(heading, *letter, cap + 1).as_bytes())
            .expect_err("over the section cap");
        assert_eq!(err.why, *why, "{heading}");
        assert_eq!(err.line, cap + 2, "{heading}");
    }
}

#[test]
fn the_active_total_is_still_16_and_it_is_checked_after_the_section_cap() {
    let mut input = section_input("DECIDE", 'D', 12);
    input.push_str(&section_input("LINKS", 'L', 4));
    let items = parse_input(input.as_bytes()).expect("12 DECIDE and 4 LINKS");
    assert_eq!(items.len(), 16);
    let mut over = section_input("DECIDE", 'D', 12);
    over.push_str(&section_input("COMING", 'C', 5));
    let err = parse_input(over.as_bytes()).expect_err("17 items under both section caps");
    assert_eq!(err.why, TOTAL);
    assert_eq!(err.line, 19);
}

#[test]
fn ten_decide_and_seven_coming_reports_the_coming_cap() {
    let mut input = section_input("DECIDE", 'D', 10);
    input.push_str(&section_input("COMING", 'C', 7));
    let err = parse_input(input.as_bytes()).expect_err("item 17 hits both limits");
    assert_eq!(err.why, "COMING holds more than 6 items");
    assert_eq!(err.line, 19);
}

#[test]
fn a_backlog_heading_is_refused_and_points_at_the_backlog_verb() {
    let err = parse_input(b"DECIDE\nD1 | now\nBACKLOG\nB1 | parked\n").expect_err("heading");
    assert_eq!(err.line, 3);
    assert_eq!(
        err.why,
        "BACKLOG is not part of this board: use `desk backlog set`"
    );
    let err = parse_input(b"DECIDE\nB1 | parked\n").expect_err("letter");
    assert_eq!(err.line, 2);
    assert_eq!(err.why, "neither a heading nor an item id");
}

fn board_class(raw: &[u8]) -> String {
    let pair = vec!["lead".to_owned(), "colead".to_owned()];
    match command(raw, &pair) {
        Command::Board => "board".to_owned(),
        Command::BoardOperand => "operand".to_owned(),
        other => format!("{other:?}"),
    }
}

#[test]
fn board_backlog_is_its_own_command_and_every_other_operand_stays_refused() {
    assert_eq!(board_class(b"/board"), "board");
    assert_eq!(board_class(b"/board more"), "operand");
    assert_eq!(board_class(b"/board Backlog"), "operand");
    assert_eq!(board_class(b"/board backlog extra"), "operand");
    let backlog = board_class(b"/board backlog");
    assert_ne!(backlog, "board");
    assert_ne!(backlog, "operand");
    assert!(
        backlog.to_ascii_lowercase().contains("backlog"),
        "{backlog}"
    );
}
