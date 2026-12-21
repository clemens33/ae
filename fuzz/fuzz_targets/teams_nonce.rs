#![no_main]

use ae::teams::{parse_nonce, render_nonce};
use libfuzzer_sys::fuzz_target;

// Hostile persisted state of the Teams bridge: the nonce manifest: epoch, seq,
// the one reserved seq (null or seq itself), and the ascending, disjoint open
// and gap seqs within 1..=seq. Every other seq up to seq names a required
// intent record.
// An accepted text is exactly what its writer writes, so a hand edit or a
// torn write never reads as different state.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(parsed) = parse_nonce(text) {
        assert_eq!(render_nonce(&parsed), text);
    }
});
