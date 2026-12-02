//! The backlog grammar by its documented rules: every refusal names its line
//! and reason, and the stored spelling is the one canonical form.

#![allow(clippy::expect_used, reason = "failed grammar fixtures need a label")]

use std::fmt::Write as _;

use super::backlog::{
    Backlog, Draft, Id, Item, MAX_ITEMS, STORED_CAP, change_ids, day, diff, drafts, encode, parse,
    parse_input, render_input, stamp, summary,
};
use crate::time::Timestamp;

const STAMP: &str = "2026-11-20T08:40:12Z";

fn at(text: &str) -> Timestamp {
    Timestamp::parse(text).expect("fixture stamp")
}

fn refused(data: &[u8]) -> (usize, &'static str) {
    let err = parse_input(data).expect_err("a refused input");
    (err.line, err.why)
}

fn stored_refused(data: &[u8]) -> (usize, &'static str) {
    let err = parse(data).expect_err("a refused record");
    (err.line, err.why)
}

fn item(number: u8, since: &str, text: &str) -> Item {
    Item {
        id: Id { number },
        since: at(since),
        text: text.to_owned(),
        links: Vec::new(),
    }
}

#[test]
fn the_input_grammar_refuses_each_malformed_line_by_number_and_reason() {
    assert_eq!(refused(b""), (0, "the input is empty"));
    assert_eq!(refused(b" \n\n"), (0, "the input is empty"));
    assert_eq!(refused(b"BACKLOG\n\xff\n"), (0, "the input is not UTF-8"));
    assert_eq!(
        refused(b"B1 | a\n"),
        (1, "an item stands before its heading")
    );
    assert_eq!(
        refused(b"BACKLOG\nBACKLOG\n"),
        (2, "the heading is repeated")
    );
    assert_eq!(
        refused(b"BACKLOG\nB1 | a\nB1 | b\n"),
        (3, "the id is used twice")
    );
    assert_eq!(
        refused(b"BACKLOG\nB1\n"),
        (2, "neither a heading nor an item id")
    );
    assert_eq!(
        refused(b"BACKLOG\nB1 | a\tb\n"),
        (2, "the text holds a control character")
    );
    assert_eq!(refused(b"BACKLOG\nB1 | \n"), (2, "the text is empty"));
    assert_eq!(
        refused(b"BACKLOG\nB1 | a | https://a.test/ | https://b.test/ | https://c.test/ | https://d.test/\n"),
        (2, "an item holds more than three links")
    );
    let long = format!("BACKLOG\nB1 | {}\n", "x".repeat(161));
    assert_eq!(
        refused(long.as_bytes()),
        (2, "the text is longer than 160 characters")
    );
}

#[test]
fn the_input_reads_the_heading_alone_as_the_empty_backlog_and_sorts_by_id() {
    assert_eq!(
        parse_input(b"BACKLOG\n").expect("heading alone"),
        Vec::new()
    );
    let parsed = parse_input(b"BACKLOG\n\nB2 | b | https://b.test/\nB1 | a\n").expect("two items");
    let ids: Vec<String> = parsed.iter().map(|draft| draft.id.to_string()).collect();
    assert_eq!(ids, ["B1", "B2"]);
    assert_eq!(parsed[1].links, ["https://b.test/"]);
}

#[test]
fn an_item_text_is_trimmed_once_and_shown_back_the_same() {
    let parsed = parse_input(b"BACKLOG\nB7 |  spaced  | https://a.test/\n").expect("trimmed");
    assert_eq!(parsed[0].text, "spaced");
    let shown = render_input(&parsed);
    assert_eq!(shown, "BACKLOG\nB7 | spaced | https://a.test/\n");
    assert_eq!(render_input(&[]), "BACKLOG\n");
}

#[test]
fn the_stored_spelling_is_refused_unless_it_is_the_canonical_one() {
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1"),
        (0, "the record ends in a torn line")
    );
    assert_eq!(
        stored_refused(b"ae-desk 1\n"),
        (1, "not an ae-desk-backlog 1 record")
    );
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1\nB1\ta\n"),
        (2, "the parked date is missing or malformed")
    );
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1\nB1\t2026-11-20 08:40:12\ta\n"),
        (2, "the parked date is missing or malformed")
    );
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1\nB1\t2026-11-20T08:40:12Z\n"),
        (2, "an item needs a text")
    );
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1\nD1\t2026-11-20T08:40:12Z\ta\n"),
        (2, "not an item id")
    );
    assert_eq!(
        stored_refused(b"ae-desk-backlog 1\nB1\t2026-11-20T08:40:12Z\t a\n"),
        (2, "the text has surrounding whitespace")
    );
    assert_eq!(
        stored_refused(
            b"ae-desk-backlog 1\nB2\t2026-11-20T08:40:12Z\tb\nB1\t2026-11-20T08:40:12Z\ta\n"
        ),
        (3, "the ids are repeated or out of order")
    );
    assert_eq!(
        stored_refused(
            b"ae-desk-backlog 1\nB1\t2026-11-20T08:40:12Z\ta\nB1\t2026-11-20T08:40:12Z\ta\n"
        ),
        (3, "the ids are repeated or out of order")
    );
}

#[test]
fn the_stored_count_and_size_have_their_own_limits() {
    let mut full = String::from("ae-desk-backlog 1\n");
    for number in 1..=MAX_ITEMS {
        writeln!(full, "B{number}\t{STAMP}\ta").expect("append item");
    }
    assert_eq!(
        parse(full.as_bytes()).expect("30 stored items").items.len(),
        30
    );
    writeln!(full, "B31\t{STAMP}\ta").expect("append item 31");
    assert_eq!(
        stored_refused(full.as_bytes()),
        (32, "BACKLOG holds more than 30 items")
    );
    let mut over = b"ae-desk-backlog 1\n".to_vec();
    over.resize(STORED_CAP + 1, b'x');
    assert_eq!(
        stored_refused(&over),
        (0, "the record is longer than the stored cap")
    );
}

#[test]
fn a_full_backlog_of_the_longest_input_fits_the_stored_cap() {
    let text = "x".repeat(120);
    let mut input = String::from("BACKLOG\n");
    let mut number = 1;
    while input.len() + 8 + text.len() <= 8192 && number <= MAX_ITEMS {
        writeln!(input, "B{number} | {text}").expect("append item");
        number += 1;
    }
    let parsed = parse_input(input.as_bytes()).expect("the input is within its limits");
    let stored = encode(&Backlog {
        items: stamp(None, &parsed, at(STAMP)),
    });
    assert!(stored.len() <= STORED_CAP, "{} bytes", stored.len());
    assert!(parse(&stored).is_ok());
}

#[test]
fn stamps_survive_an_edit_and_a_second_encode_is_the_same_bytes() {
    let first = at(STAMP);
    let later = at("2026-12-01T00:00:00Z");
    let previous = Backlog {
        items: stamp(
            None,
            &parse_input(b"BACKLOG\nB1 | a\nB2 | b\n").expect("two"),
            first,
        ),
    };
    let next = parse_input(b"BACKLOG\nB1 | a edited\nB3 | c\n").expect("edit");
    let items = stamp(Some(&previous), &next, later);
    assert_eq!(items[0].since, first, "B1 stays and keeps its date");
    assert_eq!(items[1].since, later, "B3 is new");
    let record = Backlog { items };
    let bytes = encode(&record);
    assert_eq!(encode(&parse(&bytes).expect("canonical")), bytes);
    assert_eq!(drafts(&record.items), next);
}

#[test]
fn the_diff_sees_text_and_links_and_never_the_stamp() {
    let old = vec![item(1, "2026-11-02T00:00:00Z", "a")];
    let mut moved = old.clone();
    moved[0].since = at("2026-12-01T00:00:00Z");
    assert!(diff(&old, &moved).is_empty());
    let mut linked = old.clone();
    linked[0].links = vec!["https://a.test/".to_owned()];
    let delta = diff(&old, &linked);
    assert_eq!(change_ids(&delta), "~B1");
    assert!(!delta.is_empty());
    let delta = diff(&old, &[]);
    assert_eq!(change_ids(&delta), "-B1");
    let delta = diff(&[], &old);
    assert_eq!(change_ids(&delta), "+B1");
}

#[test]
fn the_audit_words_count_one_item_in_the_singular_and_say_so_when_ids_do_not_change() {
    let one = vec![item(1, "2026-11-02T00:00:00Z", "a")];
    assert_eq!(summary(&[], &one), "backlog +B1 (1 item)");
    assert_eq!(summary(&one, &one), "backlog (1 item)");
    assert_eq!(summary(&one, &[]), "backlog -B1 (0 items)");
}

#[test]
fn a_parked_date_shows_as_the_utc_day() {
    assert_eq!(day(at(STAMP)), "2026-11-20");
    assert_eq!(day(at("2026-01-02T23:59:59Z")), "2026-01-02");
}

#[test]
fn drafts_are_the_stored_items_without_the_stamp() {
    let items = vec![Item {
        id: Id { number: 9 },
        since: at(STAMP),
        text: "t".to_owned(),
        links: vec!["https://a.test/".to_owned()],
    }];
    let expected = vec![Draft {
        id: Id { number: 9 },
        text: "t".to_owned(),
        links: vec!["https://a.test/".to_owned()],
    }];
    assert_eq!(drafts(&items), expected);
}

/// 30 items of 160 characters, each with one web link, whose input spelling
/// is exactly `shown` bytes with every line break counted, the last one too.
/// The links carry the bytes the text cannot.
fn drafts_showing(shown: usize) -> Vec<Draft> {
    let mut items: Vec<Draft> = (1..=30)
        .map(|number| Draft {
            id: Id { number },
            text: "x".repeat(160),
            links: vec!["https://example.test/".to_owned()],
        })
        .collect();
    let extra = shown - render_input(&items).len();
    for (index, draft) in items.iter_mut().enumerate() {
        let tail = extra / 30 + usize::from(index < extra % 30);
        draft.links[0].push_str(&"x".repeat(tail));
    }
    assert_eq!(render_input(&items).len(), shown);
    items
}

#[test]
fn the_cap_counts_the_input_as_show_prints_it() {
    let at_cap = drafts_showing(8192);
    let shown = render_input(&at_cap);
    assert_eq!(shown.len(), 8192);
    assert_eq!(parse_input(shown.as_bytes()).expect("at the cap"), at_cap);
    let bare = shown.trim_end_matches('\n');
    assert_eq!(bare.len(), 8191);
    assert_eq!(
        parse_input(bare.as_bytes()).expect("one byte under"),
        at_cap
    );
    // One byte more is 8192 bytes before its last line break and shows as 8193:
    // it is refused, or `desk backlog show` would print what `set` then refuses.
    let over = render_input(&drafts_showing(8193));
    let bare = over.trim_end_matches('\n');
    assert_eq!(bare.len(), 8192);
    let why = "the input is longer than 8192 bytes";
    assert_eq!(refused(bare.as_bytes()), (0, why));
    assert_eq!(refused(over.as_bytes()), (0, why));
}

#[test]
fn a_stored_record_that_would_show_over_the_cap_is_damaged() {
    let over = encode(&Backlog {
        items: stamp(None, &drafts_showing(8193), at(STAMP)),
    });
    assert!(
        over.len() <= STORED_CAP,
        "the byte cap is not what refuses it"
    );
    assert_eq!(
        stored_refused(&over),
        (0, "the record shows as more than 8192 input bytes")
    );
    let fits = encode(&Backlog {
        items: stamp(None, &drafts_showing(8192), at(STAMP)),
    });
    let read = parse(&fits).expect("a record that shows at the cap");
    let shown = render_input(&drafts(&read.items));
    assert_eq!(
        parse_input(shown.as_bytes()).expect("what show prints sets back"),
        drafts(&read.items)
    );
}

#[test]
fn a_stored_path_that_holds_the_input_separator_is_damaged() {
    let split = "ae-desk-backlog 1\nB1\t2026-11-20T08:40:12Z\ta\t/var/tmp/plan | next\n";
    assert_eq!(
        stored_refused(split.as_bytes()),
        (2, "a link holds the item separator")
    );
    let whole = "ae-desk-backlog 1\nB1\t2026-11-20T08:40:12Z\ta\t/var/tmp/a|b\n";
    assert!(parse(whole.as_bytes()).is_ok());
}
