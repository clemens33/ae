#![no_main]

use std::collections::BTreeSet;

use ae::web::sessions;
use libfuzzer_sys::fuzz_target;

// The sessions file one state root keeps for `ae web`, as the disk holds it,
// possibly hand-edited or cut short. Accepted bytes are at most the cap, hold
// at most eight records that differ, each with a 32-byte verifier, and their
// encoding is the same bytes; a refusal carries its words.
fuzz_target!(|data: &[u8]| match sessions::decode(data) {
    Ok(records) => {
        assert!(data.len() <= sessions::CAP, "at most the cap");
        assert!(records.len() <= 8, "at most eight records");
        let verifiers: BTreeSet<&[u8]> = records
            .iter()
            .map(|record| record.verifier.as_slice())
            .collect();
        assert_eq!(verifiers.len(), records.len(), "no repeat");
        assert!(
            verifiers.iter().all(|verifier| verifier.len() == 32),
            "a verifier of 32 bytes"
        );
        assert!(sessions::encode(&records) == data, "one spelling");
    }
    Err(refused) => assert!(!refused.0.is_empty(), "a refusal has words"),
});
