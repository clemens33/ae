#![no_main]

use ae::teams::{parse_intent, render_intent};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: one send intent: nonce, state,
// owner kind and key, dispatch time.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_intent(text) {
        assert_eq!(render_intent(&parsed), text);
    }
});
