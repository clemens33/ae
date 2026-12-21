#![no_main]

use ae::teams::parse_target;
use libfuzzer_sys::fuzz_target;

// The hand-editable target file. A successful parse has exactly two ids,
// and its canonical two-line form reads as the same pair.
fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some((team, channel)) = parse_target(text) {
        assert!(!team.is_empty() && !channel.is_empty());
        let canonical = format!("TEAMS_TEAM_ID={team}\nTEAMS_CHANNEL_ID={channel}\n");
        assert_eq!(parse_target(&canonical), Some((team, channel)));
    }
});
