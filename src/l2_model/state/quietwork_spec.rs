//! Acceptance at the state writer and persisted record boundaries.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance reads the private journal written by the state helper"
)]

use super::{Command, Declaration, declare, event_body, parse};
use crate::events::Event;
use crate::json::Value;
use crate::requests::Viewer;
use crate::time::Timestamp;

const REASON: &str = "hp gate log .local/quietwork/lane.log";
const TS: &str = "2026-08-26T12:00:00Z";

fn at() -> Timestamp {
    Timestamp::parse(TS).expect("fixture epoch")
}

fn words(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|word| (*word).to_owned()).collect()
}

fn declaration(parts: &[&str]) -> Declaration {
    let parsed = parse(&words(parts)).unwrap_or_else(|error| panic!("{}", error.render()));
    let Command::Declare(found) = parsed else {
        panic!("expected declaration");
    };
    found
}

fn usage(parts: &[&str]) -> String {
    parse(&words(parts))
        .expect_err("invalid --until input must be refused")
        .render()
}

fn names_cap(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    ["4h", "4 h", "four hours", "14400"]
        .into_iter()
        .any(|value| text.contains(value))
}

#[test]
fn the_writer_stores_an_absolute_deadline_with_the_working_state() {
    for (flag, seconds) in [("90m", 5_400), ("4h", 14_400)] {
        let declaration = declaration(&["working", "--until", flag, REASON]);
        assert_eq!(
            declaration.reason, REASON,
            "the flag is not part of the reason"
        );
        let body = event_body(at(), "seat", &declaration);
        let value = crate::json::parse(body.trim_end()).expect("writer emits JSON");
        let until = Timestamp::from_epoch(at().epoch() + seconds).to_string();
        assert_eq!(
            value.get("quiet_until"),
            Some(&Value::Str(until)),
            "the writer stores the absolute deadline for {flag}"
        );
        let event = Event::parse_line(body.trim_end()).expect("candidate reads writer bytes");
        assert_eq!(event.declared_state(), Some("working"));
        assert_eq!(event.summary.as_deref(), Some(REASON));
        assert_eq!(
            crate::watchdog::accepted_bound(&event),
            Some(Timestamp::from_epoch(at().epoch() + seconds)),
            "the reader accepts the actual writer record for {flag}"
        );
    }
}

#[test]
fn over_cap_has_its_own_diagnostic_and_invalid_uses_are_refused() {
    for over_cap in ["241m", "4h1m", "5h"] {
        let rendered = usage(&["working", "--until", over_cap, REASON]);
        let diagnostic = rendered.split("Usage:").next().unwrap_or_default();
        assert!(
            names_cap(diagnostic),
            "the refusal for {over_cap} names the 4h cap: {rendered}"
        );
        assert!(rendered.contains("Usage:"), "{rendered}");
    }
    for parts in [
        &["working", "--until", "0m", REASON][..],
        &["working", "--until", "nope", REASON],
        &["working", "--until"],
        &["working", "--until", "90m", "--until", "4h", REASON],
        &["working", "--until", "90m"],
        &["working", "--until", "90m", "   "],
        &["done", "--until", "90m", REASON],
    ] {
        assert!(usage(parts).contains("Usage:"), "{parts:?}");
    }
}

#[test]
fn plain_working_bytes_and_inline_mentions_keep_the_old_shape() {
    let plain = declaration(&["working", "on it"]);
    assert_eq!(
        event_body(at(), "seat", &plain),
        concat!(
            r#"{"ts":"2026-08-26T12:00:00Z","actor":"seat","action":"state","ref":"working","summary":"on it"}"#,
            "\n",
        )
    );
    let inline = declaration(&["working", "see --until 90m"]);
    let body = event_body(at(), "seat", &inline);
    assert_eq!(inline.reason, "see --until 90m");
    assert!(!body.contains("quiet_until"));
}

/// The options may follow the reason, in either spelling, until a `--`. Every row is judged, so
/// one run names each wrong one.
#[test]
fn an_option_after_the_reason_counts_until_a_double_dash() {
    let long =
        "colead reviews the plan first, evidence .local/plan.md, and I need its verdict here";
    let read = |parts: &[&str]| match parse(&words(parts)) {
        Ok(Command::Declare(found)) => Some((found.reason, found.on, found.until_secs)),
        Ok(Command::Read) | Err(_) => None,
    };
    let some = |reason: &str, on: Option<&str>, until: Option<u32>| {
        Some((reason.to_owned(), on.map(str::to_owned), until))
    };
    let rows = [
        (
            &["working", "gate", "--until", "30m"][..],
            some("gate", None, Some(1_800)),
        ),
        (
            &["working", "the", "--until=30m", "gate"],
            some("the gate", None, Some(1_800)),
        ),
        (
            &["working", "--until=1h", "gate"],
            some("gate", None, Some(3_600)),
        ),
        (
            &["waiting-agent", long, "--on", "lead"],
            some(long, Some("lead"), None),
        ),
        (
            &["waiting-agent", long, "--on=s:lead"],
            some(long, Some("s:lead"), None),
        ),
        (
            &["working", "--", "--until", "30m"],
            some("--until 30m", None, None),
        ),
        (&["working", "gate", "--until"], None),
        (&["working", "gate", "--until", "--"], None),
        (&["working", "gate", "--until", "soon"], None),
        (&["working", "gate", "--until", "30m", "--until=1h"], None),
        (&["working", "gate", "--on", "lead"], None),
        (&["done", "gate", "--until", "30m"], None),
        (&["waiting-agent", long, "--on"], None),
        (
            &["waiting-agent", long, "--on", "lead", "--on", "colead"],
            None,
        ),
        // Text, as before: a word that only looks like an option, and what follows a later `--`.
        (
            &["working", "gate", "--untill", "30m"],
            some("gate --untill 30m", None, None),
        ),
        (
            &["working", "gate", "--", "--until", "30m"],
            some("gate -- --until 30m", None, None),
        ),
    ];
    let wrong: Vec<_> = rows
        .into_iter()
        .map(|(parts, want)| (parts, read(parts), want))
        .filter(|(_, got, want)| got != want)
        .collect();
    assert!(wrong.is_empty(), "(argv, got, want): {wrong:#?}");
}

#[test]
fn bad_persisted_deadlines_keep_the_state_but_do_not_arm_a_bound() {
    let correct = r#","quiet_until":"2026-08-26T13:30:00Z""#;
    let read = |extra| {
        let line = format!(
            r#"{{"ts":"{TS}","actor":"seat","action":"state","ref":"working","summary":"{REASON}"{extra}}}"#
        );
        let event = Event::parse_line(&line).expect("quiet metadata never costs the record");
        assert_eq!(event.declared_state(), Some("working"));
        assert_eq!(event.summary.as_deref(), Some(REASON));
        crate::watchdog::accepted_bound(&event)
    };
    assert_eq!(
        read(correct),
        Some(Timestamp::from_epoch(at().epoch() + 5_400)),
        "a valid record arms a bound"
    );
    assert_eq!(
        read(r#","quiet_until":"2026-08-26T16:00:00Z""#),
        Some(Timestamp::from_epoch(at().epoch() + 14_400)),
        "the reader accepts a deadline exactly four hours out"
    );
    for extra in [
        "",
        r#","quiet_until":42"#,
        r#","quiet_until":"""#,
        r#","quiet_until":"junk""#,
        r#","quiet_until":"2026-08-26T12:00:00Z""#,
        r#","quiet_until":"2026-08-26T11:59:59Z""#,
        r#","quiet_until":"2026-08-26T16:00:01Z""#,
        r#","quiet_until":"2026-08-26T13:30:00Z","quiet_until":"2026-08-26T13:30:00Z""#,
    ] {
        assert_eq!(read(extra), None, "malformed metadata is unarmed: {extra}");
    }
    for (action, reference) in [("state", "done"), ("memo", "working")] {
        let line = format!(
            r#"{{"ts":"{TS}","actor":"seat","action":"{action}","ref":"{reference}","summary":"{REASON}"{correct}}}"#
        );
        let event = Event::parse_line(&line).expect("quiet metadata never costs the record");
        assert_eq!(event.action, action);
        assert_eq!(event.summary.as_deref(), Some(REASON));
        assert_eq!(
            crate::watchdog::accepted_bound(&event),
            None,
            "only a working state declaration can arm a deadline"
        );
    }
}

#[test]
fn prompt_and_helper_docs_describe_the_contract() {
    let pages = [
        (
            "seat prompt",
            include_str!("../../l3_services/render/core.txt"),
        ),
        (
            "watchdog",
            include_str!("../../../docs/internals/watchdog.md"),
        ),
        (
            "contract",
            include_str!("../../../docs/reference/contract.md"),
        ),
        (
            "helpers",
            include_str!("../../../docs/reference/helpers.md"),
        ),
        (
            "commands",
            include_str!("../../../docs/reference/commands.md"),
        ),
        ("usage", super::USAGE),
    ];
    for (label, text) in pages {
        let start = text
            .find("working --until")
            .unwrap_or_else(|| panic!("{label} documents working --until"));
        let guidance: String = text[start..].chars().take(1_200).collect();
        let lower = guidance.to_ascii_lowercase();
        assert!(names_cap(&guidance), "{label} names the 4h cap");
        assert!(
            (lower.contains("own") || lower.contains("your")) && lower.contains("job"),
            "{label} says to use it for the seat's own job"
        );
        assert!(
            lower.contains("log") || lower.contains("exit"),
            "{label} names the job's log or exit file"
        );
        if label == "watchdog" {
            assert!(
                lower.contains("idle_nudge") || lower.contains("idle nudge"),
                "watchdog describes the cadence"
            );
            assert!(
                ["zero", "off", "disabled"]
                    .into_iter()
                    .any(|value| lower.contains(value)),
                "zero cadence still wakes"
            );
        }
    }
}

/// Fixture export for the separate 0558c1692 reader. The environment
/// merely selects the private output directory. Default suite runs skip it.
#[test]
#[ignore = "the rollback verification explicitly supplies an owned output directory"]
fn export_real_writer_bytes_for_base_reader() {
    let path = std::env::var_os("AE_QUIETWORK_ROLLBACK_DIR").expect("owned output directory");
    let dir = std::path::Path::new(&path);
    assert!(!dir.join(crate::store::EVENTS).exists(), "fresh journal");
    let viewer = Viewer {
        display: "seat".to_owned(),
        slot: "main".to_owned(),
        session: "quietwork-probe".to_owned(),
        session_id: String::new(),
    };
    let declaration = declaration(&["working", "--until", "90m", REASON]);
    declare(dir, &viewer, &declaration, at()).expect("real state writer");
    let bytes = std::fs::read_to_string(dir.join(crate::store::EVENTS)).expect("writer journal");
    assert!(
        bytes.contains("\"quiet_until\":\"2026-08-26T13:30:00Z\""),
        "{bytes}"
    );
}
