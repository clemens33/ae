#![no_main]

use ae::teams::{parse_scan, render_scan};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the scan checkpoint: window,
// cursor, restart flag, page size, nonce candidates, horizon and the
// in-flight page. An accepted text is exactly what its writer writes, so a
// hand edit or a torn write never reads as different state. The one other
// accepted text is exactly the v2026.12.93 file, which reads as a window at
// the first page size without a continuation.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_scan(text) {
        let canonical = render_scan(&parsed);
        assert_eq!(parse_scan(&canonical).as_ref(), Some(&parsed));
        if canonical != text {
            assert_eq!(parsed.cursor, None);
            assert_eq!((parsed.top, parsed.cut_restarts), (10, 0));
        }
    }
});
