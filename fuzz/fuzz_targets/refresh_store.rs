#![no_main]

use ae::refresh_facts::proves_compaction;
use ae::tool::ToolKind;
use libfuzzer_sys::fuzz_target;

const ID: &str = "11111111-1111-4111-8111-111111111111";

// What a vendor appended to a conversation file decides whether ae calls a seat
// refreshed. A verdict on the whole is the verdict on its finished lines.
fuzz_target!(|data: &[u8]| {
    let Some((pick, rows)) = data.split_first() else {
        return;
    };
    let tool = if pick % 2 == 0 {
        ToolKind::Claude
    } else {
        ToolKind::Codex
    };
    let lines = rows
        .split_inclusive(|byte| *byte == b'\n')
        .any(|line| line.ends_with(b"\n") && proves_compaction(tool, ID, line));
    assert_eq!(proves_compaction(tool, ID, rows), lines);
    assert!(!proves_compaction(ToolKind::Grok, ID, rows));
});
