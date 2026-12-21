#![no_main]

use ae::json::{self, Value};
use ae::teams::{parse_scan, render_scan};
use libfuzzer_sys::fuzz_target;

/// The keys of the v2026.12.93 scan file, in its order.
const LEGACY: [&str; 9] = [
    "scan",
    "cursor",
    "pages",
    "restart_used",
    "candidates",
    "horizon",
    "last_now",
    "inflight",
    "classes",
];

// Hostile persisted state of the Teams bridge: the scan checkpoint: window,
// cursor, restart flag, page size, nonce candidates, horizon and the
// in-flight page. An accepted text is exactly what its writer writes, so a
// hand edit or a torn write never reads as different state. The one other
// accepted text is exactly the canonical v2026.12.93 file: it reads with
// every field kept at the first page size, and a window it left open
// restarts without its continuation, its pages and its candidates.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Some(parsed) = parse_scan(text) else {
        return;
    };
    let canonical = render_scan(&parsed);
    assert_eq!(parse_scan(&canonical).as_ref(), Some(&parsed));
    if canonical != text {
        legacy_migrated(&one_line(text), &one_line(&canonical));
    }
});

/// `old` is the v2026.12.93 schema exactly, and `new` keeps its fields.
fn legacy_migrated(old: &Value, new: &Value) {
    assert_eq!(keys(old), LEGACY);
    let mut current = LEGACY.to_vec();
    current.extend(["top", "cut_restarts"]);
    assert_eq!(keys(new), current);
    assert_eq!(new.get("top"), Some(&Value::Num(10)));
    assert_eq!(new.get("cut_restarts"), Some(&Value::Num(0)));
    let kept = [
        "scan",
        "restart_used",
        "horizon",
        "last_now",
        "inflight",
        "classes",
    ];
    for key in kept {
        assert_eq!(new.get(key), old.get(key), "{key}");
    }
    if old.get("cursor") == Some(&Value::Null) {
        for key in ["cursor", "pages", "candidates"] {
            assert_eq!(new.get(key), old.get(key), "{key}");
        }
    } else {
        assert_eq!(new.get("cursor"), Some(&Value::Null));
        assert_eq!(new.get("pages"), Some(&Value::Num(0)));
        assert_eq!(new.get("candidates"), Some(&Value::Arr(Vec::new())));
    }
}

/// One line of canonical JSON, as this crate's writers write it.
fn one_line(text: &str) -> Value {
    let Some(body) = text.strip_suffix('\n') else {
        panic!("an accepted scan text ends with its one newline");
    };
    let Ok(value) = json::parse(body) else {
        panic!("an accepted scan text is JSON");
    };
    assert_eq!(value.render(), body, "an accepted scan text is canonical");
    value
}

fn keys(value: &Value) -> Vec<&str> {
    match value {
        Value::Obj(fields) => fields.iter().map(|(key, _)| key.as_str()).collect(),
        _ => Vec::new(),
    }
}
