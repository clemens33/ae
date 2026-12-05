#![no_main]

use ae::telegram::{parse_blocked, render_blocked};
use libfuzzer_sys::fuzz_target;

// The bridge's blocked episodes, hand-editable persisted state it reads on
// every poll. Damage reads as none, an episode always names its session id,
// and what parses renders back to episodes that read the same.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let episodes = std::hint::black_box(parse_blocked(text));
    assert!(
        episodes
            .iter()
            .all(|episode| !episode.session_id.is_empty())
    );
    assert_eq!(parse_blocked(&render_blocked(&episodes)), episodes);
});
