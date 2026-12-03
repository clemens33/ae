#![no_main]

use ae::events::{Event, SessionKey};
use ae::taskrec::{Outcome, Source, fold, hold};
use ae::taskstats::{Report, render_json, render_text};
use libfuzzer_sys::fuzz_target;

const SID: &str = "11111111-1111-4111-8111-111111111111";

// One journal folded into task records, as a registered session and as an
// ended archive, then rendered, and its lines split at a fuzz-chosen point
// into a trimmed region and a kept window for the trim's task pass. Each line
// is one `events.jsonl` record; a line the journal parser refuses is skipped.
// No input may panic, the fold is a function of its records, an ended source
// has no open task, a duration is never negative, the report names no task
// text and advises nothing, and the trim pass marks only dropped lines no
// other rule kept, never more than its budget.
fuzz_target!(|data: &[u8]| {
    let (split, kept_bits, budget, body) = match data {
        [split, kept, budget, body @ ..] => (*split, *kept, usize::from(*budget), body),
        _ => return,
    };
    let text = String::from_utf8_lossy(body);
    let events: Vec<Event> = text
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .collect();
    let session = SessionKey::new("fx", SID);
    let mut tasks = Vec::new();
    for source in [Source::Registered, Source::Ended] {
        let reads = std::hint::black_box(fold(&events, session, source));
        assert_eq!(fold(&events, session, source), reads);
        for read in &reads {
            let task = &read.task;
            assert!(!task.segments.is_empty(), "a task has its first segment");
            assert!(task.duration().is_none_or(|seconds| seconds >= 0));
            assert!(
                !(source == Source::Ended && task.outcome == Outcome::Open),
                "an ended session holds no open task"
            );
            assert_eq!(
                task.terminal.is_some(),
                read.unit.closing.is_some(),
                "a terminal time is the closing record's"
            );
            assert!(
                read.unit
                    .activations
                    .iter()
                    .all(|at| *at > read.unit.opening)
            );
            tasks.push(("fx".to_owned(), task.clone()));
        }
    }
    let report = Report {
        tasks,
        registered: 1,
        archived: 1,
        unreadable: Vec::new(),
        unparsed: 0,
    };
    let rendered = render_text(&report);
    for word in ["recommend", "best", "prefer", "rank"] {
        assert!(!rendered.contains(word), "no advice: {word}");
    }
    let _ = std::hint::black_box(render_json(&report));

    let lines: Vec<&str> = text.lines().collect();
    let cut = usize::from(split).min(lines.len());
    let (dropped, window) = lines.split_at(cut);
    let kept: Vec<bool> = (0..dropped.len())
        .map(|at| kept_bits & (1 << (at % 8)) != 0)
        .collect();
    let marks = hold(dropped, window, &kept, session, budget);
    assert_eq!(marks.len(), dropped.len());
    assert!(marks.iter().filter(|mark| **mark).count() <= budget);
    assert!(
        marks
            .iter()
            .zip(&kept)
            .all(|(mark, kept)| !(*mark && *kept)),
        "the pass marks only lines no other rule kept"
    );
    assert_eq!(hold(dropped, window, &kept, session, budget), marks);
});
