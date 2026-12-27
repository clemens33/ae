#![no_main]

use ae::fleet_state::{copies, row};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    for line in text.lines() {
        if let Some((n, seat, status)) = row(line) {
            assert!(n > 0 && !seat.is_empty());
            assert!(["ok", "failed", "timeout", "limit", "skipped"].contains(&status));
            assert_eq!(line.split('\t').count(), 5);
        }
        if let Some(n) = copies(line) {
            assert!(n > 0);
            assert_eq!(line.split('\t').next().map(str::len), Some(64));
        }
    }
});
