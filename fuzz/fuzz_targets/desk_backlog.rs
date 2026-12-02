#![no_main]

use ae::desk::backlog::{
    Backlog, INPUT_CAP, diff, drafts, encode, parse, parse_input, render_input, stamp,
};
use ae::time::Timestamp;
use libfuzzer_sys::fuzz_target;

// The backlog record and the orchestrator's input for it: a second
// hand-editable persisted file beside the board's. The stored grammar has one
// spelling per backlog, so a record that parses must encode back to the very
// bytes read. An input that parses must stamp into a record that parses back
// to the same items, show back as an input that parses to the same drafts,
// and keep every stamp when it is set again over what it produced. A record
// that parses must show as an input that parses back to its own drafts: what
// `desk backlog show` prints for a readable record always sets.
fuzz_target!(|data: &[u8]| {
    if let Ok(record) = std::hint::black_box(parse(data)) {
        assert_eq!(
            encode(&record),
            data,
            "a parsed record encodes back to itself"
        );
        let shown = render_input(&drafts(&record.items));
        assert!(
            shown.len() <= INPUT_CAP,
            "a readable record shows within the cap"
        );
        assert_eq!(
            parse_input(shown.as_bytes()).expect("a readable record shows as an input"),
            drafts(&record.items),
            "a readable record shows as an input that sets back"
        );
    }
    if let Ok(parsed) = std::hint::black_box(parse_input(data)) {
        let now = Timestamp::from_epoch(0);
        let items = stamp(None, &parsed, now);
        let record = Backlog { items };
        let stored = encode(&record);
        let again = parse(&stored).expect("an encoded backlog parses");
        assert_eq!(again, record, "the encoded backlog parses back to itself");
        let shown = render_input(&drafts(&record.items));
        assert!(
            shown.len() <= INPUT_CAP,
            "an accepted input shows within the cap"
        );
        assert_eq!(
            parse_input(shown.as_bytes()).expect("a shown backlog is an input"),
            parsed,
            "show then set keeps the drafts"
        );
        let later = Timestamp::from_epoch(86_400);
        let kept = stamp(Some(&record), &parsed, later);
        assert_eq!(kept, record.items, "an id that stays keeps its stamp");
        assert!(diff(&record.items, &kept).is_empty());
    }
});
