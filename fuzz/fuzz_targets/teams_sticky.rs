#![no_main]

use ae::teams::parse_selection;
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the Teams `/use` selection:
// exactly one rendered session and seat line.
// An accepted text is exactly the one line the selection writer writes.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some((session, agent)) = parse_selection(text) {
        assert_eq!(format!("{session}\t{agent}\n"), text);
    }
});
