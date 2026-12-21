#![no_main]

use ae::teams::{parse_record, render_record};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: one ingress ledger record: the
// pinned body, route, effect and owed post.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_record(text) {
        assert_eq!(render_record(&parsed), text);
    }
});
