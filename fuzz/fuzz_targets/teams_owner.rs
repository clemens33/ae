#![no_main]

use libfuzzer_sys::fuzz_target;

// `teams/owner` names the daemon a stop may kill. A crashed write, a human or
// another tool can leave any bytes there. The parser is bounded and accepts
// only the one spelling `render` writes, so a value that parses must render
// back to the bytes it was given, and no input may panic.
fuzz_target!(|data: &[u8]| {
    if let Some(parsed) = ae::teams_lifecycle::owner::parse(data) {
        let rendered = ae::teams_lifecycle::owner::render(&parsed);
        assert_eq!(
            rendered.as_deref().map(str::as_bytes),
            Some(data),
            "a parsed owner must render back to its bytes"
        );
    }
});
