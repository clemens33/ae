#![no_main]

use libfuzzer_sys::fuzz_target;

// A codex config layer is a hand-edited file and an argv override is the
// owner's text: both are hostile input to the steer launch's conflict reader.
// The reader must never panic, a document that is not UTF-8 is unread, the
// two entry points agree, and a readable document plus a title table never
// reads as less than a title conflict (ae never loses a conflict by reading
// more). The same bytes, split into words, drive the argv readers.
fuzz_target!(|data: &[u8]| {
    use ae::codex_config::{Conflict, argv, argv_profiles, document, layer};
    let read = layer(data);
    assert_eq!(document(data), read.conflict);
    if std::str::from_utf8(data).is_err() {
        assert_eq!(read.conflict, Some(Conflict::Config));
    }
    if read.conflict.is_none() {
        let mut more = data.to_vec();
        more.extend_from_slice(b"\n[tui]\nterminal_title = []\n");
        assert!(document(&more) >= Some(Conflict::Title));
    }
    let text = String::from_utf8_lossy(data);
    let words: Vec<String> = std::iter::once("codex")
        .chain(text.split(['\n', ' ']))
        .map(str::to_owned)
        .collect();
    let _ = std::hint::black_box(argv(&words));
    let _ = std::hint::black_box(argv_profiles(&words));
    let readable = ae::codex_config::slim_readable(data, &words[1..]);
    if std::str::from_utf8(data).is_err() {
        assert!(!readable);
    }
});
