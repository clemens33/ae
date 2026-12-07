#![no_main]

use libfuzzer_sys::fuzz_target;

// The owner-edited `[orchestrator_wake]` section of the global config: hostile
// text read every watchdog cycle of the orchestrator session and by `ae doctor`.
// The first line is also read as a zone answer. No reader may panic; every
// accepted row keeps the grammar's caps and its turn stays one bounded body;
// every warning is one line; every due slot is a reference the row names.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (zone, _) = text.split_once('\n').unwrap_or((text.as_ref(), ""));
    let offset = ae::watchdog::schedwake::zone_offset(Some(zone));
    if let Ok(offset) = offset {
        assert!(offset.abs() <= 14 * 3600 + 59 * 60);
    }
    for config in [text.to_string(), format!("[orchestrator_wake]\n{text}\n")] {
        let schedule = ae::watchdog::schedwake::parse(&config);
        for refusal in &schedule.refused {
            let warning = refusal.warning();
            assert!(!warning.contains('\n'), "{warning:?}");
            assert!(warning.contains("[orchestrator_wake]"));
        }
        let mut names = Vec::new();
        for row in &schedule.rows {
            assert!(!row.id.is_empty() && row.id.len() <= ae::watchdog::schedwake::MAX_NAME);
            assert!(!names.contains(&row.id), "a name applies once");
            names.push(row.id.clone());
            assert!(
                !row.prompt.is_empty() && row.prompt.len() <= ae::watchdog::schedwake::MAX_PROMPT
            );
            assert!(!row.prompt.chars().any(char::is_control));
            let turn = ae::watchdog::schedwake::turn_text(row);
            assert_eq!(turn.lines().count(), 2, "{turn:?}");
            for now in [0_i64, 1_765_000_000, 1_765_043_999, -86_401] {
                for offset in [0_i64, 19_800, -43_200, 50_400] {
                    let slot = ae::watchdog::schedwake::due_reference(row, now, offset);
                    let at = slot
                        .strip_prefix(&format!("{}@", row.id))
                        .expect("the slot names its row");
                    assert_eq!(at.len(), 16, "{slot}");
                }
            }
        }
    }
});
