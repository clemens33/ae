#![no_main]

use ae::teams::{FailureKind, read_envelope};
use libfuzzer_sys::fuzz_target;

// Both raw JSON and a one-event SSE response carry untrusted nested text.
fuzz_target!(|data: &[u8]| {
    for sse in [false, true] {
        let result = read_envelope(data, sse);
        if data.len() > 32 * 1024 * 1024 {
            assert_eq!(result, Err(FailureKind::TooLarge));
        } else if let Ok(text) = result {
            assert!(text.len() <= data.len());
        }
    }
});
