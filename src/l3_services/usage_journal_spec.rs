//! The retire-row scan of a session journal: what it keeps, what it leaves
//! out and says so, and that the way the bytes arrive changes nothing.
#![allow(
    clippy::expect_used,
    reason = "in-memory journal fixtures read back in one test"
)]

use super::claude;
use super::{
    Born, CLAUDE_STREAM_MAX_BYTES, ClaudeRead, Coverage, EVENTS_ROW_MAX_BYTES, JournalScan,
    LastByte, RETIRED_LOCATE_MAX, RetiredSeat, Retirement, SeatUsage, TableLine, Tokens,
    births_note, scan_journal, seat_notes, stream_refusal, token_cells, unmatched_births,
    wrapped_names,
};
use std::io::{BufRead, BufReader, Cursor, Read};

const ID: &str = "0199c0de-1234-4890-abcd-ef0123456789";
const SUMMARY: &str = "tool=claude profile=local config_home= config_home_base=";

fn retire(name: &str, id: Option<&str>, slot: Option<&str>, summary: Option<&str>) -> String {
    let id = id.map_or_else(String::new, |id| format!(r#","ref":"{id}""#));
    let slot = slot.map_or_else(String::new, |slot| format!(r#","target_slot":"{slot}""#));
    let summary = summary.map_or_else(String::new, |text| format!(r#","summary":"{text}""#));
    format!(
        r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"retire","target":"{name}"{id}{slot}{summary}}}"#
    )
}

fn seat(name: &str, slot: &str) -> Retirement {
    Retirement::Seat(RetiredSeat {
        name: name.to_owned(),
        slot: slot.to_owned(),
        tool: "claude".to_owned(),
        profile: "local".to_owned(),
        config_home: String::new(),
        config_home_base: String::new(),
        reference: ID.to_owned(),
    })
}

fn scan(bytes: &[u8]) -> JournalScan {
    scan_journal(bytes).expect("an in-memory journal reads")
}

#[test]
fn a_complete_row_is_kept_and_an_unterminated_final_row_is_not() {
    let whole = retire("one", Some(ID), Some("spawned.0"), Some(SUMMARY));
    let torn = retire("two", Some(ID), Some("spawned.1"), Some(SUMMARY));
    let kept = scan(format!("{whole}\n{torn}\n").as_bytes());
    assert_eq!(
        kept.retirements,
        [seat("one", "spawned.0"), seat("two", "spawned.1")]
    );
    let cut = scan(format!("{whole}\n{torn}").as_bytes());
    assert_eq!(cut.retirements, [seat("one", "spawned.0")]);
    assert_eq!(scan(b""), JournalScan::default());
    assert_eq!(scan(b"\n\n\n"), JournalScan::default());
    assert_eq!(
        scan(format!("{whole}\r\n").as_bytes()).retirements,
        [seat("one", "spawned.0")]
    );
}

#[test]
fn bytes_arriving_in_any_chunks_change_nothing() {
    let rows = [
        retire("a", Some(ID), Some("spawned.0"), Some(SUMMARY)),
        retire("legacy", None, None, None),
        retire("b", Some(ID), None, Some(SUMMARY)),
        "not json at all".to_owned(),
        retire("c", None, Some("spawned.2"), Some(SUMMARY)),
        format!(
            r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"state","summary":"{}"}}"#,
            "x".repeat(200)
        ),
    ];
    let text = format!("{}\n{}", rows.join("\n"), "tail without a newline");
    let whole = scan(text.as_bytes());
    for capacity in [1, 2, 7, 64] {
        let chunked = scan_journal(BufReader::with_capacity(
            capacity,
            Cursor::new(text.as_bytes()),
        ))
        .expect("chunked read");
        assert_eq!(chunked, whole, "buffer of {capacity} bytes");
    }
}

#[test]
fn an_overlong_row_is_counted_and_never_hides_the_next_row() {
    let long = format!(
        r#"{{"ts":"2026-09-10T09:00:00Z","actor":"lead","action":"state","summary":"{}"}}"#,
        "y".repeat(EVENTS_ROW_MAX_BYTES + 1)
    );
    let next = retire("after", Some(ID), Some("spawned.0"), Some(SUMMARY));
    let found = scan(format!("{long}\n{next}\n").as_bytes());
    assert_eq!(found.overlong_rows, 1);
    assert_eq!(found.retirements, [seat("after", "spawned.0")]);
}

#[test]
fn a_row_that_cannot_locate_its_seat_says_why() {
    let found = scan(
        [
            retire("nosummary", Some(ID), Some("spawned.0"), None),
            retire("noid", None, Some("spawned.1"), Some(SUMMARY)),
            retire("badid", Some("not-an-id"), Some("spawned.2"), Some(SUMMARY)),
            retire("noslot", Some(ID), None, Some(SUMMARY)),
            retire("bad name!", Some(ID), Some("spawned.3"), Some(SUMMARY)),
            retire("old", None, None, None),
        ]
        .join("\n")
        .as_bytes(),
    );
    // The last row has no LF, so only the first five are complete rows.
    let reasons: Vec<(&str, &str, &str)> = found
        .retirements
        .iter()
        .map(|retirement| match retirement {
            Retirement::Unlocated { name, slot, reason } => (name.as_str(), slot.as_str(), *reason),
            Retirement::Seat(seat) => (seat.name.as_str(), seat.slot.as_str(), "located"),
            Retirement::Capped { name, slot, .. } => (name.as_str(), slot.as_str(), "capped"),
        })
        .collect();
    assert_eq!(
        reasons,
        [
            (
                "nosummary",
                "spawned.0",
                "retire record has no usable summary"
            ),
            (
                "noid",
                "spawned.1",
                "retire record names no valid conversation id"
            ),
            (
                "badid",
                "spawned.2",
                "retire record names no valid conversation id"
            ),
            ("noslot", "?", "retire record names no valid slot"),
        ]
    );
    assert!(found.legacy.is_empty(), "the unterminated row is not a row");
}

#[test]
fn every_valid_row_stays_named_whatever_the_count() {
    // More rows than any fixed row cap would keep: none is dropped.
    let total = 70_000;
    let rows: String = (0..total)
        .map(|n| retire(&format!("old{n}"), None, None, None) + "\n")
        .collect();
    let found = scan(rows.as_bytes());
    assert_eq!(found.legacy.len(), total);
    assert_eq!(found.legacy[0], "old0");
    assert_eq!(found.legacy[total - 1], "old69999");
    assert!(found.retirements.is_empty());
}

#[test]
fn rows_past_the_locate_cap_keep_only_their_identity() {
    let total = RETIRED_LOCATE_MAX + 5;
    let rows: String = (0..total)
        .map(|n| {
            let slot = format!("spawned.{n}");
            retire(&format!("w{n}"), Some(ID), Some(&slot), Some(SUMMARY)) + "\n"
        })
        .collect();
    let found = scan(rows.as_bytes());
    assert_eq!(found.retirements.len(), total);
    let seated = found
        .retirements
        .iter()
        .filter(|row| matches!(row, Retirement::Seat(_)))
        .count();
    assert_eq!(seated, RETIRED_LOCATE_MAX);
    assert_eq!(
        found.retirements[RETIRED_LOCATE_MAX],
        Retirement::Capped {
            name: format!("w{RETIRED_LOCATE_MAX}"),
            slot: format!("spawned.{RETIRED_LOCATE_MAX}"),
            tool: "claude".to_owned(),
        }
    );
    assert!(
        found.retirements[RETIRED_LOCATE_MAX..]
            .iter()
            .all(|row| matches!(row, Retirement::Capped { .. }))
    );
}

#[test]
fn only_a_tool_with_a_transcript_source_spends_the_locate_allowance() {
    let opencode = "tool=opencode profile=local config_home= config_home_base=";
    let row = |name: String, slot: usize, summary: &str| {
        format!(
            "{}\n",
            retire(
                &name,
                Some(ID),
                Some(&format!("spawned.{slot}")),
                Some(summary)
            )
        )
    };
    let mut rows = String::new();
    // Unsupported retirements first, more than the allowance, then supported
    // ones, then one more unsupported after the allowance is spent.
    for n in 0..RETIRED_LOCATE_MAX {
        rows.push_str(&row(format!("oc{n}"), n, opencode));
    }
    for n in 0..RETIRED_LOCATE_MAX + 2 {
        rows.push_str(&row(format!("cl{n}"), n, SUMMARY));
    }
    rows.push_str(&row("late".to_owned(), 7, opencode));
    let found = scan(rows.as_bytes());
    let named = |name: &str| {
        found
            .retirements
            .iter()
            .find(|row| match row {
                Retirement::Seat(seat) => seat.name == name,
                Retirement::Capped { name: held, .. }
                | Retirement::Unlocated { name: held, .. } => held == name,
            })
            .expect("every row is named")
    };
    // An unsupported row locates nothing, so it keeps only its identity.
    let identity_only = |name: &str| match named(name) {
        Retirement::Seat(seat) => {
            seat.tool == "opencode"
                && seat.profile.is_empty()
                && seat.config_home.is_empty()
                && seat.config_home_base.is_empty()
                && seat.reference.is_empty()
        }
        _ => false,
    };
    for n in 0..RETIRED_LOCATE_MAX {
        assert!(identity_only(&format!("oc{n}")));
    }
    assert!(identity_only("late"));
    assert!(matches!(
        named("cl0"),
        Retirement::Seat(seat) if seat.reference == ID && seat.profile == "local"
    ));
    for n in 0..RETIRED_LOCATE_MAX {
        assert!(matches!(named(&format!("cl{n}")), Retirement::Seat(_)));
    }
    for n in RETIRED_LOCATE_MAX..RETIRED_LOCATE_MAX + 2 {
        assert!(matches!(
            named(&format!("cl{n}")),
            Retirement::Capped { .. }
        ));
    }
}

#[test]
fn the_stream_ceiling_refuses_only_what_exceeds_it_and_names_its_exact_length() {
    const GIB: u64 = 1 << 30;
    assert_eq!(stream_refusal(16 * GIB, 16 * GIB), None);
    assert_eq!(stream_refusal(0, 16 * GIB), None);
    // One byte over reads as the same rounded size, so the bytes are named.
    assert_eq!(
        stream_refusal(16 * GIB + 1, 16 * GIB).as_deref(),
        Some("transcript 16 GiB (17179869185 B) exceeds the 16 GiB stream ceiling")
    );
    assert_eq!(
        stream_refusal(100, 99).as_deref(),
        Some("transcript 100 B (100 B) exceeds the 99 B stream ceiling")
    );
}

fn birth_id(n: u32) -> String {
    format!("0199c0de-1234-4890-abcd-ef01{n:08x}")
}

fn birth(name: &str, slot: &str, n: u32) -> String {
    format!(
        r#"{{"ts":"2026-11-01T10:00:00Z","actor":"lead","action":"worker-birth","target":"{name}","target_slot":"{slot}","birth_v":1,"birth":"{}","birth_tool":"claude"}}"#,
        birth_id(n)
    )
}

fn born(name: &str, slot: &str) -> Born {
    Born {
        name: name.to_owned(),
        slot: slot.to_owned(),
    }
}

#[test]
fn a_certificate_names_its_worker_once_and_a_damaged_one_names_nobody() {
    let damaged = birth("broken", "spawned.9", 9).replace(
        r#""birth_v":1"#,
        r#""birth_v":1,"target_session_id":"nope""#,
    );
    let rows = [
        birth("scout", "spawned.0", 1),
        birth("scout", "spawned.0", 1),
        birth("rover", "spawned.1", 2),
        damaged,
        birth("bad name!", "spawned.3", 3),
        birth("slotless", "main-ish", 4),
    ]
    .join("\n")
        + "\n";
    let found = scan(rows.as_bytes());
    assert_eq!(
        found.births,
        [born("scout", "spawned.0"), born("rover", "spawned.1")]
    );
}

fn names(found: &JournalScan) -> Vec<&str> {
    found.births.iter().map(|born| born.name.as_str()).collect()
}

#[test]
fn a_later_retire_row_accounts_for_an_earlier_certificate_only() {
    let rows = [
        birth("kept", "spawned.0", 1),
        birth("moved", "spawned.1", 2),
        birth("legacy", "spawned.3", 4),
        birth("lost", "spawned.4", 5),
        birth("twice", "spawned.5", 6),
        birth("twice", "spawned.5", 7),
        retire("kept", Some(ID), Some("spawned.0"), Some(SUMMARY)),
        // A retire row whose slot is unusable still names the seat.
        retire("moved", Some(ID), Some("nowhere"), Some(SUMMARY)),
        retire("legacy", None, None, None),
        retire("twice", Some(ID), Some("spawned.5"), Some(SUMMARY)),
    ]
    .join("\n")
        + "\n";
    let found = scan(rows.as_bytes());
    assert_eq!(
        names(&found),
        ["lost", "twice"],
        "one retire row closes one of two certificates"
    );
    // The slot decides: a retire row of another slot closes nothing of it.
    let other = [
        birth("scout", "spawned.0", 1),
        retire("scout", Some(ID), Some("spawned.1"), Some(SUMMARY)),
    ]
    .join("\n")
        + "\n";
    assert_eq!(names(&scan(other.as_bytes())), ["scout"]);
}

#[test]
fn a_retire_row_before_a_certificate_accounts_for_none_of_it() {
    for earlier in [
        retire("scout", Some(ID), Some("spawned.0"), Some(SUMMARY)),
        retire("scout", Some(ID), Some("nowhere"), Some(SUMMARY)),
        retire("scout", None, None, None),
    ] {
        let rows = format!("{earlier}\n{}\n", birth("scout", "spawned.0", 1));
        let found = scan(rows.as_bytes());
        assert_eq!(names(&found), ["scout"], "{earlier}");
        assert_eq!(unmatched_births(&found, &[]), ["scout".to_owned()]);
    }
    // The same two rows the other way round leave nothing open.
    let rows = format!(
        "{}\n{}\n",
        birth("scout", "spawned.0", 1),
        retire("scout", Some(ID), Some("spawned.0"), Some(SUMMARY))
    );
    assert!(scan(rows.as_bytes()).births.is_empty());
}

#[test]
fn a_live_seat_accounts_for_the_latest_open_certificate_of_its_slot() {
    let rows = [
        birth("live", "spawned.2", 3),
        birth("lost", "spawned.4", 5),
        birth("reborn", "spawned.0", 1),
        birth("reborn", "spawned.0", 2),
    ]
    .join("\n")
        + "\n";
    let found = scan(rows.as_bytes());
    let live = [("live", "spawned.2"), ("reborn", "spawned.0")];
    assert_eq!(
        unmatched_births(&found, &live),
        ["lost".to_owned(), "reborn".to_owned()],
        "the earlier reborn certificate stays named"
    );
    assert_eq!(
        unmatched_births(&found, &[]),
        ["live", "lost", "reborn", "reborn"].map(str::to_owned)
    );
}

#[test]
fn a_live_seat_with_several_usage_rows_accounts_for_one_certificate() {
    let rows = [
        birth("reborn", "spawned.0", 1),
        birth("reborn", "spawned.0", 2),
    ]
    .join("\n")
        + "\n";
    let found = scan(rows.as_bytes());
    let live = [("reborn", "spawned.0"), ("reborn", "spawned.0")];
    assert_eq!(unmatched_births(&found, &live), ["reborn".to_owned()]);
}

#[test]
fn births_are_kept_whatever_the_count_and_the_chunk_width() {
    let rows: String = (0..3000_u32)
        .map(|n| birth(&format!("w{n}"), &format!("spawned.{n}"), n) + "\n")
        .collect();
    let one = scan(rows.as_bytes());
    assert_eq!(one.births.len(), 3000);
    for width in [1_usize, 7, 64] {
        let reader = BufReader::with_capacity(width, Cursor::new(rows.as_bytes()));
        assert_eq!(scan_journal(reader).expect("reads"), one);
    }
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_births_note_names_up_to_three_workers_and_counts_the_rest() {
    assert_eq!(
        births_note("s", &owned(&["a"])),
        "s  retired: no retire row for 1 worker births: a"
    );
    assert_eq!(
        births_note("s", &owned(&["a", "b", "c"])),
        "s  retired: no retire row for 3 worker births: a, b, c"
    );
    assert_eq!(
        births_note("s", &owned(&["a", "b", "c", "d"])),
        "s  retired: no retire row for 4 worker births: a, b, c, +1 more; full list: --json"
    );
    let many: Vec<String> = (0..793).map(|n| format!("w{n}")).collect();
    assert_eq!(
        births_note("s", &many),
        "s  retired: no retire row for 793 worker births: w0, w1, w2, +790 more; full list: --json"
    );
}

/// A certificate that one queue closed is skipped when the other queue reaches
/// it, so each retire row closes a different certificate, whichever kind of
/// retire row comes first.
#[test]
fn a_certificate_closed_through_one_queue_is_skipped_by_the_other() {
    let rows = |rows: &[String]| rows.join("\n") + "\n";
    // The slot queue closes the first certificate, then the name queue must
    // pass it by and close the second.
    let slot_then_name = rows(&[
        birth("twin", "spawned.0", 1),
        birth("twin", "spawned.1", 2),
        retire("twin", Some(ID), Some("spawned.0"), Some(SUMMARY)),
        retire("twin", None, None, None),
    ]);
    assert!(scan(slot_then_name.as_bytes()).births.is_empty());
    // With a third certificate the same two rows leave exactly that one open.
    let with_third = rows(&[
        birth("twin", "spawned.0", 1),
        birth("twin", "spawned.1", 2),
        birth("twin", "spawned.2", 3),
        retire("twin", Some(ID), Some("spawned.0"), Some(SUMMARY)),
        retire("twin", None, None, None),
    ]);
    assert_eq!(
        scan(with_third.as_bytes()).births,
        [born("twin", "spawned.2")]
    );
    // The name queue closes the first certificate of one slot, then the slot
    // queue must pass it by and close the second.
    let name_then_slot = rows(&[
        birth("twin", "spawned.0", 1),
        birth("twin", "spawned.0", 2),
        retire("twin", None, None, None),
        retire("twin", Some(ID), Some("spawned.0"), Some(SUMMARY)),
    ]);
    assert!(scan(name_then_slot.as_bytes()).births.is_empty());
}

/// The row cap counts the bytes of a row without its LF: a retire row of
/// exactly the cap is read, one byte more is skipped and counted.
#[test]
fn a_row_of_exactly_the_cap_is_read_and_one_byte_more_is_skipped() {
    let row = |pad: usize| {
        let summary = format!(
            "tool=claude profile=local config_home={} config_home_base=",
            "h".repeat(pad)
        );
        retire("fat", Some(ID), Some("spawned.0"), Some(&summary))
    };
    // The cap is the documented 64 KiB: the fixtures are built at the literal
    // lengths, never from the constant under test.
    let pad = 65_536 - row(0).len();
    let exact = row(pad);
    assert_eq!(exact.len(), 65_536);
    let found = scan(format!("{exact}\n").as_bytes());
    assert_eq!(found.overlong_rows, 0);
    assert_eq!(found.retirements.len(), 1);
    let found = scan(format!("{}\n", row(pad + 1)).as_bytes());
    assert_eq!(found.overlong_rows, 1);
    assert!(found.retirements.is_empty());
}

/// The wrapper remembers the last byte it handed out, through either door of
/// the reader: a plain read and a fill-and-consume.
#[test]
fn the_last_byte_reader_remembers_what_it_consumed_by_read_or_by_consume() {
    let mut by_read = LastByte {
        inner: Cursor::new(b"ab\n".to_vec()),
        last: None,
    };
    let mut out = [0_u8; 8];
    assert_eq!(by_read.read(&mut out).expect("reads"), 3);
    assert_eq!(by_read.last, Some(b'\n'));
    assert_eq!(by_read.read(&mut out).expect("reads"), 0);
    assert_eq!(
        by_read.last,
        Some(b'\n'),
        "end of input keeps the last byte"
    );
    let mut by_consume = LastByte {
        inner: Cursor::new(b"xyz".to_vec()),
        last: None,
    };
    assert_eq!(by_consume.fill_buf().expect("fills"), b"xyz");
    by_consume.consume(2);
    assert_eq!(by_consume.last, Some(b'y'));
}

/// The stream ceiling is the 16 GiB the command reference names; the pin is
/// the literal byte count, not an expression of the constant.
#[test]
fn the_stream_ceiling_is_sixteen_gibibytes() {
    assert_eq!(CLAUDE_STREAM_MAX_BYTES, 17_179_869_184);
}

fn note_texts(lines: Vec<TableLine>) -> Vec<String> {
    lines
        .into_iter()
        .filter_map(|line| match line {
            TableLine::Note(text) => Some(text),
            TableLine::Cells(_) => None,
        })
        .collect()
}

#[test]
fn a_note_wraps_where_the_next_name_no_longer_fits_in_a_hundred_columns() {
    // "p: " and 40 columns of name, then ", " and 55 more reach exactly 100.
    let first = "a".repeat(40);
    let fits = "b".repeat(55);
    let spills = "b".repeat(56);
    assert_eq!(
        note_texts(wrapped_names("p: ", &[&first, &fits])),
        [format!("p: {first}, {fits}")]
    );
    assert_eq!(
        note_texts(wrapped_names("p: ", &[&first, &spills])),
        [format!("p: {first}"), format!("p: {spills}")]
    );
    assert_eq!(
        note_texts(wrapped_names("p: ", &[&first, &fits, "c"])),
        [format!("p: {first}, {fits}"), "p: c".to_owned()]
    );
    assert!(note_texts(wrapped_names("p: ", &[])).is_empty());
}

fn seat_row(name: &str, coverage: Coverage, reason: Option<&str>) -> SeatUsage {
    SeatUsage {
        seat: name.to_owned(),
        slot: "spawned.0".to_owned(),
        tool: "claude".to_owned(),
        model: "?".to_owned(),
        tokens: Tokens::default(),
        usd_micro: None,
        observed_at: None,
        retired: false,
        coverage,
        approximate: false,
        reason: reason.map(str::to_owned),
    }
}

#[test]
fn seat_notes_group_by_kind_and_reason_in_first_seen_order() {
    let unread = |name: &str, reason: &str| {
        seat_row(name, Coverage::Unreadable(reason.to_owned()), Some(reason))
    };
    let seats = [
        unread("a", "x"),
        unread("b", "x"),
        unread("c", "y"),
        seat_row("d", Coverage::Truncated, Some("x")),
        seat_row("e", Coverage::Unlocated, Some("x")),
        seat_row("f", Coverage::Read, None),
        unread("g", "x"),
    ];
    assert_eq!(
        note_texts(seat_notes("s", &seats)),
        [
            "s  unread (x): a, b, g",
            "s  unread (y): c",
            "s  partial (x): d",
            "s  unlocated (x): e",
        ]
    );
    assert!(note_texts(seat_notes("s", &[])).is_empty());
}

fn claude_line(message: &str) -> String {
    format!(
        r#"{{"type":"assistant","requestId":"rq","message":{{"id":"{message}","model":"m","usage":{{"input_tokens":1,"output_tokens":0}}}}}}"#
    )
}

/// One keyed record in the parent and one in a sidechain. The parent is parsed
/// under `parent_allowance` bytes. The sidechain is parsed with the default
/// allowance, which its one record fits.
fn claude_read(parent_allowance: usize, skipped_lines: u64) -> ClaudeRead {
    let retained = claude::Retained::new(parent_allowance);
    let mut parser = claude::Parser::with_retained(&retained);
    parser.push(claude_line("p").as_bytes());
    ClaudeRead {
        parent: parser.finish(),
        sidechains: vec![claude::parse(claude_line("s").as_bytes())],
        observed_at: None,
        skipped_lines,
    }
}

#[test]
fn a_partial_read_names_each_cause_with_its_count() {
    // A complete parent proves the sidechain replays: nothing is partial.
    assert_eq!(claude_read(usize::MAX, 0).partial_reason(), None);
    // A parent that kept nothing dropped one record and cannot rule out the
    // sidechain's one.
    assert_eq!(
        claude_read(0, 0).partial_reason().as_deref(),
        Some(
            "retained-memory budget spent (1 usage records dropped); 1 sidechain usage records not added: the parent transcript dropped records, so replays cannot be ruled out"
        )
    );
    // Each count stands alone: skipped lines, with and without a drop.
    assert_eq!(
        claude_read(usize::MAX, 1).partial_reason().as_deref(),
        Some("1 line over the 1 MiB line cap was skipped")
    );
    assert_eq!(
        claude_read(usize::MAX, 3).partial_reason().as_deref(),
        Some("3 lines over the 1 MiB line cap were skipped")
    );
    assert_eq!(
        claude_read(0, 2).partial_reason().as_deref(),
        Some(
            "2 lines over the 1 MiB line cap were skipped; retained-memory budget spent (1 usage records dropped); 1 sidechain usage records not added: the parent transcript dropped records, so replays cannot be ruled out"
        )
    );
}

#[test]
fn a_truncated_row_shows_the_mark_only_when_its_figures_are_approximate() {
    let mut seat = seat_row("a", Coverage::Truncated, Some("x"));
    seat.tokens = Tokens {
        input: 1_500,
        cache_write: 2,
        cache_read: 3_000_000,
        output: 4,
        ..Tokens::default()
    };
    // Nothing was read: the figures are not usage, however they are filled.
    let unknown = || "?".to_owned();
    assert_eq!(
        token_cells(&seat),
        (unknown(), unknown(), unknown(), unknown())
    );
    // A partial read: real figures, each marked.
    seat.approximate = true;
    assert_eq!(
        token_cells(&seat),
        (
            "1k~".to_owned(),
            "2~".to_owned(),
            "3.0M~".to_owned(),
            "4~".to_owned()
        )
    );
}
