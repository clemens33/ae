#![no_main]

use libfuzzer_sys::fuzz_target;

// The statusline feed's two hostile inputs: the payload Claude Code pipes to a
// statusline, and ae's own record of it, which anything on the machine can
// edit. Only a version 1 record changes spelling when written back.
fuzz_target!(|data: &[u8]| {
    let _ = std::hint::black_box(ae::quota::feed::extract(data));
    if let Ok(record) = ae::quota::feed::parse(data) {
        let Some(text) = ae::quota::feed::render(&record) else {
            panic!("a parsed record must render");
        };
        assert!(text.starts_with("ae-quota-feed 2\n"));
        if data.starts_with(b"ae-quota-feed 1\n") {
            assert_eq!(ae::quota::feed::parse(text.as_bytes()), Ok(record));
        } else {
            assert_eq!(text.as_bytes(), data);
        }
    }
});
