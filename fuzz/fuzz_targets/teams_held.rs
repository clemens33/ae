#![no_main]

use ae::teams::{parse_held, render_held};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the roots the last scan held:
// one canonical id row per line.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_held(text) {
        assert_eq!(render_held(&parsed), text);
    }
});
