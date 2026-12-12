//! The retire-row scan of a session journal: what it keeps, what it leaves
//! out and says so, and that the way the bytes arrive changes nothing.
#![allow(
    clippy::expect_used,
    reason = "in-memory journal fixtures read back in one test"
)]

use super::{
    Born, EVENTS_ROW_MAX_BYTES, JournalScan, RETIRED_LOCATE_MAX, RetiredSeat, Retirement,
    births_note, scan_journal, stream_refusal, unmatched_births,
};
use std::io::{BufReader, Cursor};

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
