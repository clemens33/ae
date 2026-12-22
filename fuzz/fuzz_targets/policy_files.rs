#![no_main]

use ae::policy::{Due, Proof};
use libfuzzer_sys::fuzz_target;

// The proof and the debt of a seat's instructions: hand-editable files that
// decide whether ae calls a seat current. Whatever parses must render to a
// document that parses to the same value.
fuzz_target!(|data: &[u8]| {
    if let Ok(proof) = Proof::parse(data) {
        let text = proof.render().expect("a parsed proof is writable");
        assert_eq!(Proof::parse(text.as_bytes()), Ok(proof));
    }
    if let Ok(due) = Due::parse(data, i64::MAX) {
        assert_eq!(Due::parse(due.render().as_bytes(), i64::MAX), Ok(due));
    }
});
