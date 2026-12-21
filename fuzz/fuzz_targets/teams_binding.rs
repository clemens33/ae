#![no_main]

use ae::teams::{parse_binding, render_binding};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the bridge binding file: exactly
// one lowercase 64-hex digest and a newline.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_binding(text) {
        assert_eq!(render_binding(&parsed), text);
    }
});
