#![no_main]

use ae::hookstate::{Class, FileFact, Memory, Phase, RECORD_CAP, Screen, Turn, decide, parse};
use libfuzzer_sys::fuzz_target;

// The record of the Claude state module is a file in the session folder, hostile input. No bytes
// may panic; an accepted record fits the cap, names a process and canonical ids, keeps its class
// to its phase, and the table answers every screen for it.
fuzz_target!(|data: &[u8]| {
    let canonical = |id: &str| {
        id.len() == 36
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'))
    };
    let record = parse(data);
    if let Some(record) = &record {
        assert!(data.len() <= RECORD_CAP && record.pid > 0);
        assert!(canonical(&record.session));
        assert!(record.prompt.is_empty() || canonical(&record.prompt));
        let classed = matches!(record.phase, Phase::Failed | Phase::Asks);
        assert_eq!(record.class != Class::None, classed);
    }
    let row = record.as_ref().map(|record| FileFact {
        turn: [Turn::Running, Turn::Ended, Turn::Failed][data.len() % 3],
        prompt: record.prompt.clone(),
        row_at: record.n,
        grown_at: record.at,
        class: Class::None,
    });
    let screens = [
        Screen::Busy,
        Screen::Idle,
        Screen::Failed,
        Screen::Asks,
        Screen::Unknown,
    ];
    let mut memory = Memory::default();
    for screen in screens {
        for now in [0, u64::MAX] {
            let hook = record.as_ref();
            let _ = decide("launch", hook, row.as_ref(), screen, now, &mut memory);
        }
    }
});
