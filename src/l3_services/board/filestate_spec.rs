//! X2 and X3: measured Codex event shapes through the same bounded reader as filestate.
use super::{Carry, Meta, Seen, ToolKind, fact};
use crate::hookstate::{Class, FileFact, Turn};

const START: &str = r#""type":"task_started","turn_id":"a","root_turn_id":"a","turn_attribution":{"turn_id":"a","root_turn_id":"a","parent_turn_id":null}"#;
const END: &str = r#""type":"task_complete","turn_id":"a","root_turn_id":"a""#;
const LIMIT: &str = r#""error":{"message":"secret","codex_error_info":"usage_limit_exceeded"}"#;

fn rollout(tag: &str, rows: &[&str], word: &str) -> Option<FileFact> {
    let dir = std::env::temp_dir().join(format!("ae-cx-{tag}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("rollout");
    let mut body = concat!(
        r#"{"type":"session_meta","payload":{"id":"sid"}}"#, "\n",
        r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"text":"AE_CODEX_LAUNCH_ID=token"}]}}"#, "\n"
    ).to_owned();
    let meta = Meta::parse("seat.main=lead\nharness_session.main=sid\nlaunch_id.main=token\n");
    let mut seen = Seen {
        path,
        since: 1_700_000_000,
        ..Seen::default()
    };
    let read = |s: &mut Seen| s.read(&dir, &meta, &meta.roster()[0], ToolKind::steered());
    let year = if tag == "old" { 2020 } else { 2026 };
    for row in rows {
        if *row == "jump" {
            std::fs::write(&seen.path, &body).unwrap();
            assert_eq!(read(&mut seen), Some("ended"));
            body.push_str(&" ".repeat(super::super::LINE_CAP + 1));
            body.push('\n');
            continue;
        }
        let line = format!(
            r#"{{"timestamp":"{year}-12-31T22:27:09.111Z","type":"event_msg","payload":{{{row}}}}}"#
        );
        body.extend([line.as_str(), "\n"]);
    }
    std::fs::write(&seen.path, body).unwrap();
    let got = read(&mut seen);
    std::fs::remove_file(&seen.path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert_eq!(got, Some(word), "legacy filestate: {tag}");
    seen.pair = Some((seen.cached, "idle"));
    fact(&Carry::from([("main".into(), seen)]), "main")
}

#[test]
fn hookstate165_codex_class_comes_from_the_error_of_the_current_turn() {
    let http = |status| format!(r#"{{"http_connection_failed":{{"http_status_code":{status}}}}}"#);
    for (info, class) in [
        (r#""usage_limit_exceeded""#, Class::Limit),
        (r#""unauthorized""#, Class::Login),
        (r#"{"stream":{"http_status_code":401}}"#, Class::Login),
        (&http(401), Class::Login),
        (&http(403), Class::Api),
        (r#""internal_server_error""#, Class::Api),
        (r#""other""#, Class::Api),
        ("null", Class::Api),
    ] {
        let end = format!(r#"{END},"error":{{"message":"401","codex_error_info":{info}}}"#);
        let got = rollout("cause", &[START, &end], "ended").unwrap();
        assert_eq!((got.turn, got.class), (Turn::Failed, class), "{info}");
    }
    let failure = format!("{END},{LIMIT}");
    let missing = format!(r#"{END},"error":{{"message":"unauthorized"}}"#);
    let got = rollout("missing", &[START, &missing], "ended").unwrap();
    assert_eq!(got.class, Class::Api);
    let other = failure.replace(r#""a""#, r#""b""#);
    let next = START.replace(r#""a""#, r#""b""#);
    let clean = format!(r#"{END},"error":null"#);
    let abort = r#""type":"turn_aborted","turn_id":"a","root_turn_id":"a","reason":"interrupted""#;
    for row in [END, abort] {
        let b = row.replace(r#""a""#, r#""b""#);
        for (middle, legacy) in [(next.as_str(), "ended"), ("jump", "no start")] {
            let got = rollout("again", &[START, &failure, middle, &b], legacy).unwrap();
            assert_eq!((got.turn, got.class), (Turn::Ended, Class::None));
        }
    }
    for (rows, word, turn) in [
        (vec![START, &failure, &next], "running", Turn::Running),
        (vec![START, &other], "running", Turn::Running),
        (vec![START, &clean], "ended", Turn::Ended),
        (vec![START, abort], "ended", Turn::Ended),
    ] {
        let got = rollout("order", &rows, word).unwrap();
        assert_eq!((got.turn, got.class), (turn, Class::None));
    }
}

#[test]
fn hookstate165_codex_only_a_fresh_root_end_can_bridge_the_unread_middle() {
    let gap = " ".repeat(super::super::LINE_CAP + 1);
    let end = format!("{END},{LIMIT}");
    for tail in [
        end.replace(r#""root_turn_id":"a""#, r#""root_turn_id":"b""#),
        end.replace(r#","root_turn_id":"a""#, ""),
    ] {
        assert!(rollout("child", &[START, &gap, &tail], "no start").is_none());
    }
    assert!(rollout("old", &[START, &gap, &end], "no start").is_none());
    let got = rollout("root", &[START, &gap, &end], "no start").unwrap();
    assert_eq!((got.turn, got.class), (Turn::Failed, Class::Limit));
}
