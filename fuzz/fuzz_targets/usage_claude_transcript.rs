#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    const NOW: i64 = 1_788_870_600;
    let whole = data.len().is_multiple_of(2);

    let boundary = data.first().is_none_or(|byte| byte & 1 == 1);
    let hourly = ae::usage::hourly::parse(data, boundary, whole, NOW, false);
    let _ = std::hint::black_box(hourly.finish(NOW));
    let parent = ae::usage::claude::parse(data);
    let sidechain = ae::usage::claude::parse(data.get(data.len() / 2..).unwrap_or_default());
    let _ = std::hint::black_box(ae::usage::claude::reduce(&parent, &[sidechain]));

    // The same stream under a small seat-wide allowance: the allowance never
    // underflows and a loss is counted, never silent. When the default
    // allowance holds the whole stream (every input the fuzzer builds), a
    // stream that lost nothing parses exactly as the default one, and a loss
    // can only lower the grand total. A single model's total is not monotonic:
    // a lost later snapshot can leave a key under another model.
    let allowance = usize::from(data.first().copied().unwrap_or(0)) * 48;
    let retained = ae::usage::claude::Retained::new(allowance);
    let mut bounded = ae::usage::claude::Parser::with_retained(&retained);
    for line in data.split(|byte| *byte == b'\n') {
        bounded.push(line);
    }
    let bounded = bounded.finish();
    assert!(retained.left() <= allowance);
    let unbounded = ae::usage::claude::parse(data);
    if unbounded.dropped() == 0 {
        if bounded.dropped() == 0 {
            assert_eq!(bounded, unbounded);
        }
        let sum = |parsed: &ae::usage::claude::Parsed| {
            ae::usage::claude::reduce(parsed, &[])
                .iter()
                .fold(0_u64, |sum, usage| {
                    [
                        usage.tokens.input,
                        usage.tokens.cache_write,
                        usage.tokens.cache_read,
                        usage.tokens.output,
                    ]
                    .iter()
                    .fold(sum, |sum, part| sum.saturating_add(*part))
                })
        };
        assert!(sum(&bounded) <= sum(&unbounded));
    }
    // A parent that lost a record proves no replay (the unit spec pins what
    // that leaves out); here only that every reach holds together.
    let side = ae::usage::claude::parse(data.get(data.len() / 2..).unwrap_or_default());
    let _ = std::hint::black_box(ae::usage::claude::reduce(
        &bounded,
        std::slice::from_ref(&side),
    ));
    let _ = std::hint::black_box(ae::usage::claude::unproven_replays(
        &bounded,
        std::slice::from_ref(&side),
    ));
});
