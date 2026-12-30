#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The first byte sizes the chunks, 1..=256, so chunk-boundary paths in
    // the ONE splitter are exercised; the second byte is the reply mode
    // (bit 2 the console default, else `& 1` the `--assistant` flag); the rest is
    // the transcript. A missing byte is off.
    let (chunk, rest) = match data.split_first() {
        Some((size, rest)) => (usize::from(*size) % 256 + 1, rest),
        None => (1, data),
    };
    let (replies, bytes) = match rest.split_first() {
        Some((flag, rest)) if flag & 4 == 4 => (ae::board::Replies::ToHuman, rest),
        Some((flag, rest)) if flag & 1 == 1 => (ae::board::Replies::All, rest),
        Some((_, rest)) => (ae::board::Replies::Off, rest),
        None => (ae::board::Replies::Off, rest),
    };
    ae::board::filestate::fuzz(bytes, ae::tool::ToolKind::Codex);
    let mut splitter = ae::board::Splitter::new();
    for piece in bytes.chunks(chunk) {
        splitter.feed(piece);
    }
    let streamed = splitter.finish().with_replies(replies);
    let (rows, coverage) =
        ae::board::codex::read_stream(&streamed, "s:seat", "fuzz.jsonl", ae::tool::ToolKind::Codex);
    // The door's path: `feed_each` lends each line to `read_fed`, none kept.
    let mut streaming = ae::board::Splitter::new();
    let fed = ae::board::codex::read_fed(
        &mut |each| {
            for piece in bytes.chunks(chunk) {
                streaming.feed_each(piece, &mut |line| each(&line));
            }
            streaming.ending()
        },
        &ae::board::Binding::default().with_replies(replies),
        "s:seat",
        "fuzz.jsonl",
        ae::tool::ToolKind::Codex,
    );
    assert_eq!((&fed.0, &fed.1), (&rows, &coverage));
    assert_eq!(streaming.ending(), streamed.ending());
    let _ = std::hint::black_box(ae::board::collect(rows));
    let _ = std::hint::black_box(coverage);

    // The steer receipt over the same chunks: an exact record starts a
    // newline-terminated line whose decoded typed text is the ask, and the
    // first line's conversation id never panics.
    let mut receipt_split = ae::board::Splitter::new();
    let receipt = ae::board::codex::user_receipt(
        &mut |each| {
            for piece in bytes.chunks(chunk) {
                receipt_split.feed_each(piece, &mut |line| each(&line));
            }
            receipt_split.ending()
        },
        RECEIPT_PAYLOAD,
        RECEIPT_ID,
    );
    if let ae::board::codex::Receipt::Exact { offset, .. } = &receipt {
        let start = usize::try_from(*offset).expect("an offset inside the input");
        assert!(
            start == 0 || bytes[start - 1] == b'\n',
            "an exact record starts a line"
        );
        let line = bytes[start..]
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        assert!(
            bytes.len() > start + line.len(),
            "an exact record ends in a newline"
        );
        // Decoded, as the receipt reads it: an escaped id is the same id.
        let text = std::str::from_utf8(line).expect("an exact record is UTF-8");
        let value = ae::json::parse(text).expect("an exact record is JSON");
        let typed = match value
            .get("payload")
            .and_then(|payload| payload.get("content"))
        {
            Some(ae::json::Value::Arr(parts)) => {
                parts.first().and_then(|part| part.get_str("text"))
            }
            _ => None,
        };
        assert_eq!(
            typed,
            Some(RECEIPT_PAYLOAD),
            "an exact record types the ask"
        );
    }
    let first = bytes
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let _ = std::hint::black_box(ae::board::codex::conversation_id(first));
    // Every line as the turn scan reads it: the cheap filter never refuses a
    // line the full read takes as a boundary.
    for line in bytes.split(|byte| *byte == b'\n') {
        let boundary = ae::board::codex::turn_boundary(line);
        if matches!(
            boundary,
            Some(
                ae::board::codex::Boundary::Started { .. }
                    | ae::board::codex::Boundary::Ended { .. }
            )
        ) {
            assert!(
                ae::board::codex::may_be_boundary(line),
                "a boundary the filter would skip"
            );
        }
    }
});

/// The ask the receipt looks for; the `steer-receipt` seed carries it.
const RECEIPT_ID: &str = "ae-20260102T030405Z-0fedcba9";
const RECEIPT_PAYLOAD: &str =
    "⟦ae:msg from human:chat⟧\nREQUEST ae-20260102T030405Z-0fedcba9 from human:chat: fuzz";
