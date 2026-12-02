//! The per-section caps of `desk set` input: each section takes its cap and
//! refuses the item after its last with its own words, at that item's line.

use std::fmt::Write as _;

use super::parse_input;

/// `count` short items in the section, under its heading.
fn section_with(heading: &str, letter: char, count: usize) -> String {
    let mut text = format!("{heading}\n");
    for number in 1..=count {
        writeln!(text, "{letter}{number} | item {number}").expect("append to String");
    }
    text
}

#[test]
fn each_section_takes_its_cap_and_refuses_the_next_item_with_its_own_words() {
    for (heading, letter, cap, why) in [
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
    ] {
        let full = section_with(heading, letter, cap);
        assert!(
            parse_input(full.as_bytes()).is_ok(),
            "{heading} takes {cap} items"
        );
        let over = section_with(heading, letter, cap + 1);
        let refused = parse_input(over.as_bytes()).expect_err("one item past the cap");
        assert_eq!(
            (refused.line, refused.why),
            (cap + 2, why),
            "{heading} refuses item {}",
            cap + 1
        );
    }
}
