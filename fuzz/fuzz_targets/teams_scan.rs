#![no_main]

use ae::json::{self, Value};
use ae::teams::{parse_scan, render_scan};
use libfuzzer_sys::fuzz_target;

/// The keys of the v2026.12.93 scan file, in its order.
const V93: [&str; 9] = [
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

/// The keys v2026.12.94 appended: the page size and the cut count.
const V94: [&str; 2] = ["top", "cut_restarts"];

/// The key the current file appends: the ids the window listed so far.
const LISTED: &str = "listed";

// Hostile persisted state of the Teams bridge: the scan checkpoint: window,
// cursor, restart flag, page size, nonce candidates, horizon, the in-flight
// page and the ids the window listed. An accepted text is exactly what its
// writer writes, so a hand edit or a torn write never reads as different
// state. The other accepted texts are exactly the canonical v2026.12.93 and
// v2026.12.94 files: they read with every field kept and no listed ids, the
// v2026.12.93 one at the first page size, and a window either left open,
// its checkpointed last page included, restarts without its continuation,
// its pages and its candidates.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Some(parsed) = parse_scan(text) else {
        return;
    };
    let canonical = render_scan(&parsed);
    assert_eq!(parse_scan(&canonical).as_ref(), Some(&parsed));
    let new = one_line(&canonical);
    assert_eq!(keys(&new), current_keys());
    let Some(Value::Arr(listed)) = new.get(LISTED) else {
        panic!("the current file names its listed ids");
    };
    let mut distinct = std::collections::BTreeSet::new();
    for id in listed {
        let Some(id) = id.as_str() else {
            panic!("a listed id is a string");
        };
        assert!(
            !id.is_empty() && distinct.insert(id),
            "listed ids are distinct and nonempty"
        );
    }
    if canonical != text {
        legacy_migrated(&one_line(text), &new);
    }
});

fn current_keys() -> Vec<&'static str> {
    let mut keys = V93.to_vec();
    keys.extend(V94);
    keys.push(LISTED);
    keys
}

/// `old` is exactly the v2026.12.93 or the v2026.12.94 schema, and `new`
/// keeps its fields.
fn legacy_migrated(old: &Value, new: &Value) {
    let old_keys = keys(old);
    let mut v94 = V93.to_vec();
    v94.extend(V94);
    if old_keys == v94 {
        for key in V94 {
            assert_eq!(new.get(key), old.get(key), "{key}");
        }
    } else {
        assert_eq!(old_keys, V93);
        assert_eq!(new.get("top"), Some(&Value::Num(10)));
        assert_eq!(new.get("cut_restarts"), Some(&Value::Num(0)));
    }
    assert_eq!(new.get(LISTED), Some(&Value::Arr(Vec::new())));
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
    let fresh = old.get("cursor") == Some(&Value::Null) && old.get("pages") == Some(&Value::Num(0));
    if fresh {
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
