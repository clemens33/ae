#![no_main]

use libfuzzer_sys::fuzz_target;

// The evidence record is persisted state anything on the machine can edit, and
// `ae profiles picture` shows its cells. The decode is strict: no input panics,
// and whatever decodes renders back to bytes that decode to the same record.
fuzz_target!(|data: &[u8]| {
    if let Ok(record) = std::hint::black_box(ae::evidence::store::Record::parse(data)) {
        let rendered = record.render();
        assert_eq!(
            ae::evidence::store::Record::parse(rendered.as_bytes()),
            Ok(record),
            "a decoded record must render back to itself"
        );
    }
});
