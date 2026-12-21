#![no_main]

use ae::teams::cursor_matches;
use libfuzzer_sys::fuzz_target;

// The cursor is untrusted, even if its origin was the connector. Exercise
// both the URI parser and percent-decoded component proof with invented ids.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if cursor_matches(text, "team-example", "19:channel@example.test") {
        assert!(text.len() <= 4096);
        assert!(!text.chars().any(char::is_control));
        assert!(!cursor_matches(
            text,
            "team-other",
            "19:channel@example.test"
        ));
        assert!(!cursor_matches(
            text,
            "team-example",
            "19:other@example.test"
        ));
    }
});
