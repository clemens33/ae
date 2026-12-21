#![no_main]

use ae::teams::{parse_halt, render_halt};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the halt file: durable halts,
// the rate hold, streaks, told keys, episodes, the open outage and the last
// success.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_halt(text) {
        assert_eq!(render_halt(&parsed), text);
    }
});
