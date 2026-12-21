#![no_main]

use ae::teams::{parse_sent_ids, render_sent_ids};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the created ids of the
// provenance store: canonical rows, valid nonces, no id twice.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_sent_ids(text) {
        assert_eq!(render_sent_ids(&parsed), text);
    }
});
