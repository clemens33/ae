#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Some(card) = ae::cards::parse(bytes) {
        let wire = card.render();
        assert_eq!(
            ae::cards::parse(wire.as_bytes()).map(|c| c.render()),
            Some(wire)
        );
    }
});
