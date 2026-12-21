#![no_main]

use libfuzzer_sys::fuzz_target;

// `teams/source` names the config and home every automatic bridge start uses,
// `teams/revive-told` the refusals the revive already told, and
// `teams/spawning` the second a revive reserved its spawn. A crashed write, a
// human or another tool can leave any bytes in each. All three parsers
// accept only the one spelling their renderer writes, so a value that parses
// must render back to the bytes it was given, and no input may panic.
fuzz_target!(|data: &[u8]| {
    use ae::teams_lifecycle::source;
    if let Some(parsed) = source::parse(data) {
        assert_eq!(
            source::render(&parsed).as_deref().map(str::as_bytes),
            Some(data),
            "a parsed source must render back to its bytes"
        );
    }
    if let Some(told) = source::parse_told(data) {
        assert_eq!(
            source::render_told(&told).as_bytes(),
            data,
            "parsed told refusals must render back to their bytes"
        );
    }
    if let Some(at) = source::parse_spawning(data) {
        assert_eq!(
            source::render_spawning(at).as_bytes(),
            data,
            "a parsed spawning reservation must render back to its bytes"
        );
    }
});
