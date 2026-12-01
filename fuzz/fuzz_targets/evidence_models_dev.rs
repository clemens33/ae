#![no_main]

use libfuzzer_sys::fuzz_target;

// The models.dev body is vendor bytes behind one GET: anything may come back.
// The parse is bounded and refuses a duplicate key, a deep nesting or a wrong
// shape as a whole. Every cell it accepts carries a citation that shows as one
// host and path without a control character, and never Artificial Analysis'
// host.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Some(shown) = ae::evidence::modelsdev::citation(text) {
            let shown = shown.to_string();
            assert!(shown.is_ascii() && !shown.chars().any(char::is_control));
            assert!(!shown.contains([' ', '?', '#']));
        }
    }
    if let Ok(parsed) = std::hint::black_box(ae::evidence::modelsdev::parse(data)) {
        assert!(data.len() <= ae::evidence::modelsdev::MAX_BODY);
        assert!(parsed.cells.len() <= ae::evidence::modelsdev::CELLS_MAX);
        for cell in &parsed.cells {
            let shown = ae::evidence::modelsdev::citation(cell.source()).expect("a cited cell");
            let host = shown.host.trim_end_matches('.');
            assert!(host != "artificialanalysis.ai" && !host.ends_with(".artificialanalysis.ai"));
        }
    }
});
