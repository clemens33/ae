#![no_main]

use ae::events::{Event, SessionKey};
use ae::watchdog::login::{RELEASED_ACTION, SUSPECTED_ACTION, standing};
use libfuzzer_sys::fuzz_target;

const SEAT: &str = r#""target":"scout","target_slot":"spawned.0","target_session":"s""#;

fn record(action: &str, reference: &str, rest: &str) -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"2026-11-30T10:00:00Z","actor":"watchdog","action":"{action}","ref":"{reference}",{SEAT}{rest}}}"#
    ))
    .expect("a synthetic record parses")
}

// One seat's journal folded for its suspected login. Each line is one
// `events.jsonl` record; a line the journal parser refuses is skipped, as every
// reader skips it. No input may panic, the fold is a function of its records, a
// standing episode has a key and at most one source of the versioned grammar,
// an onset booked last stands, only its own release, the slot's retire or a
// proved birth certificate in the slot ends it, and a foreign or malformed release does not.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let events: Vec<Event> = text
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .collect();
    let fold = |events: &[Event]| {
        standing(events, SessionKey::named("s"), "spawned.0", "scout")
            .map(|found| (found.episode.to_owned(), found.source.map(str::to_owned)))
    };
    let read = std::hint::black_box(fold(&events));
    assert_eq!(fold(&events), read);
    if let Some((episode, source)) = &read {
        assert!(!episode.is_empty());
        if let Some(source) = source {
            let hex = source.strip_prefix("v1:").expect("the known version");
            assert_eq!(hex.len(), 64);
            assert!(
                hex.bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            );
        }
    }
    let after = |tail: &[Event]| {
        let mut grown = events.clone();
        grown.push(record(
            SUSPECTED_ACTION,
            "login:fuzz",
            r#","login_source":"v9:x""#,
        ));
        grown.extend_from_slice(tail);
        fold(&grown)
    };
    let open = Some(("login:fuzz".to_owned(), None));
    assert_eq!(after(&[]), open, "an onset booked last stands");
    assert_eq!(after(&[record(RELEASED_ACTION, "login:other", "")]), open);
    assert_eq!(after(&[record("alert-cleared", "login:fuzz", "")]), open);
    assert_eq!(after(&[record("spawn", "login:fuzz", "")]), open);
    assert_eq!(after(&[record(RELEASED_ACTION, "login:fuzz", "")]), None);
    assert_eq!(after(&[record("retire", "any", "")]), None);
    assert_eq!(after(&[record("worker-birth", "any", "")]), open);
    let born = Event::parse_line(
        r#"{"ts":"2026-11-30T10:00:00Z","actor":"lead","action":"worker-birth","target":"scout","target_slot":"spawned.0","birth_v":1,"birth":"22222222-2222-4222-8222-222222222222","birth_tool":"claude","birth_profile":"fable"}"#,
    )
    .expect("a synthetic certificate parses");
    assert_eq!(after(&[born]), None);
});
