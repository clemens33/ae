//! relaywake trim acceptance: a resume trim keeps a held relay claim and the
//! status echoes that prove its replies and closure were read as one unit, so
//! a kept claim never reads unread again. A claim that goes takes its echoes
//! with it only when the claim itself goes; an echo of no claim is held by
//! nothing.

use super::hold;
use crate::events::SessionKey;
use crate::relay::{ATTEMPT, RESULT};

const S: &str = "fixture";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const FILL: &str = r#"{"ts":"2026-09-02T00:00:00Z","actor":"human","action":"memo"}"#;
const KEY: SessionKey<'static> = SessionKey {
    name: S,
    id: Some(SID),
};

fn record(actor: &str, action: &str, target: &str, id: &str, extra: &str) -> String {
    format!(
        r#"{{"ts":"2026-09-01T10:00:00Z","actor":"{actor}","action":"{action}","target":"{target}","ref":"{id}"{extra}}}"#
    )
}

fn chat_ask(id: &str) -> String {
    let to = format!(
        r#","target_slot":"main","target_session":"{S}","target_session_id":"{SID}","target_server":"/s","target_pane":"%1","target_session_uuid":"u""#
    );
    record("console:local", "ask", "lead", id, &to)
}

fn claim(id: &str, mode: &str, cited: &str) -> String {
    let extra = format!(r#","relay_mode":"{mode}","owner_input":"{cited}""#);
    record("lead", ATTEMPT, "t:lead", id, &extra)
}

fn result(id: &str) -> String {
    record("lead", RESULT, "t:lead", id, r#","outcome":"sent""#)
}

/// The echo `relay --status` journals for a read answer.
fn reply_echo(id: &str) -> String {
    record(
        "ae:relay",
        "chat",
        "",
        id,
        r#","summary":"reply a1b2c3 from main: done""#,
    )
}

/// The echo `relay --status` journals for a read closure.
fn terminal_echo(id: &str) -> String {
    record(
        "ae:relay",
        "chat",
        "",
        id,
        r#","summary":"terminal cancelled""#,
    )
}

fn refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

fn marks(old: &[String], new: &[String], cap: usize) -> Vec<bool> {
    let got = hold(&refs(old), &refs(new), &[], KEY, cap);
    assert_eq!(got.marks.len(), old.len());
    assert_eq!(got.marks.iter().filter(|mark| **mark).count(), got.kept);
    assert!(got.kept <= cap);
    let kept: Vec<String> = old
        .iter()
        .zip(&got.marks)
        .filter(|(_, mark)| **mark)
        .map(|(line, _)| line.clone())
        .collect();
    let again = hold(&refs(&kept), &refs(new), &[], KEY, cap);
    assert_eq!(again.marks, vec![true; kept.len()], "a second trim cuts");
    got.marks
}

#[test]
fn rw_t1_a_held_bound_relay_keeps_its_read_echoes() {
    let fill = [FILL.to_owned()];
    for echo in [reply_echo("r"), terminal_echo("r")] {
        let old = [
            chat_ask("c"),
            claim("r", "bound", "c"),
            result("r"),
            echo.clone(),
        ];
        assert_eq!(marks(&old, &fill, 4000), [true; 4], "{echo}");
        // Under any cap the read proof goes no earlier than its claim; the
        // cap may still shed the result first, as it does today.
        for cap in 0..=4 {
            let kept = marks(&old, &fill, cap);
            assert!(
                !kept[1] || kept[3],
                "cap {cap}: claim without its echo {kept:?}"
            );
        }
    }
}

#[test]
fn rw_t1_an_unfinished_or_split_relay_keeps_its_read_echoes() {
    let fill = [FILL.to_owned()];
    let unfinished = [claim("r", "interim", ""), reply_echo("r")];
    assert_eq!(marks(&unfinished, &fill, 4000), [true, true]);
    let split = [claim("r", "interim", ""), terminal_echo("r")];
    assert_eq!(marks(&split, &[result("r")], 4000), [true, true]);
}

#[test]
fn rw_t1_a_relay_that_goes_takes_its_echoes_and_a_lone_echo_is_held_by_nothing() {
    let fill = [FILL.to_owned()];
    let closed = [
        claim("r", "interim", ""),
        result("r"),
        reply_echo("r"),
        terminal_echo("r"),
    ];
    assert_eq!(marks(&closed, &fill, 4000), [false; 4]);
    assert_eq!(marks(&[reply_echo("r")], &fill, 4000), [false]);
    assert_eq!(marks(&[terminal_echo("r")], &fill, 4000), [false]);
    // Another relay's echo stays out of this relay's unit.
    let other = [claim("r", "interim", ""), reply_echo("s")];
    assert_eq!(marks(&other, &fill, 4000), [true, false]);
}
