#![no_main]

use std::io::{BufReader, Cursor};

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The first byte picks how the reader hands the bytes over; the rest is
    // the journal. The scan is a function of the bytes, never of the chunks.
    let (width, journal) = match data.split_first() {
        Some((first, rest)) => (usize::from(*first) % 67 + 1, rest),
        None => (1, data),
    };
    let whole = ae::usage::scan_journal(Cursor::new(journal));
    let chunked = ae::usage::scan_journal(BufReader::with_capacity(width, Cursor::new(journal)));
    match (whole, chunked) {
        (Ok(whole), Ok(chunked)) => {
            assert_eq!(whole, chunked, "chunk width {width}");
            // A torn final row never counts: dropping it changes nothing.
            if let Some(end) = journal.iter().rposition(|byte| *byte == b'\n') {
                let cut = ae::usage::scan_journal(Cursor::new(&journal[..=end]));
                assert_eq!(cut.ok(), Some(whole));
            }
        }
        (whole, chunked) => panic!("an in-memory read failed: {whole:?} {chunked:?}"),
    }
});
