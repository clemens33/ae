#![no_main]

use ae::birth::{self, Record};
use ae::events::{Event, SessionKey};
use ae::taskrec::{Outcome, Read, Source, fold, hold};
use ae::taskstats::{Report, render_json, render_text};
use libfuzzer_sys::fuzz_target;

const SID: &str = "11111111-1111-4111-8111-111111111111";

/// Whether an `observed` fact states `model` of segment `at`'s launch: of the
/// opening's session, the task's slot and birth, with a whole start key, inside
/// the span that segment is in force, which a start of another launch ends.
fn stated(events: &[Event], read: &Read, at: usize, model: &str) -> bool {
    let segments = &read.task.segments;
    let (Some(born), Some(launch)) = (
        segments.first().and_then(|first| first.launch.as_deref()),
        segments
            .get(at)
            .and_then(|segment| segment.launch.as_deref()),
    ) else {
        return false;
    };
    let unit = &read.unit;
    let Some(opening) = events.get(unit.opening) else {
        return false;
    };
    let slot = read.task.slot.as_str();
    let begin = at
        .checked_sub(1)
        .and_then(|before| unit.activations.get(before))
        .copied()
        .unwrap_or(unit.opening);
    let ends = unit.closing.unwrap_or(events.len());
    let foreign = unit.witnesses.iter().copied().find(|start| {
        *start > begin
            && events
                .get(*start)
                .and_then(|event| event.reference.as_deref())
                .and_then(|key| key.split(':').nth(1))
                != Some(launch)
    });
    let end = foreign.map_or(ends, |start| start.min(ends));
    events
        .get(begin + 1..end)
        .unwrap_or_default()
        .iter()
        .any(|event| match birth::decode(event) {
            Some(Ok(Record::Fact(fact))) => {
                fact.kind == "observed"
                    && fact.session.as_deref() == opening.target_session_id.value()
                    && event.target_slot.value() == Some(slot)
                    && fact.birth == born
                    && fact.observed_model.as_deref() == Some(model)
                    && fact.start.is_some_and(|key| whole_key(&key, slot, launch))
            }
            _ => false,
        })
}

/// `<slot>:<launch>:<pid>` of exactly `slot` and `launch`: a worker slot, a
/// lowercase uuid and a `u32` pid with no sign and no leading zero.
fn whole_key(key: &str, slot: &str, launch: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let worker = slot == "main"
        || ["worker.", "spawned."]
            .iter()
            .any(|prefix| slot.strip_prefix(prefix).is_some_and(digits));
    let uuid = launch.len() == 36
        && launch.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        });
    worker
        && uuid
        && matches!(
            key.split(':').collect::<Vec<_>>().as_slice(),
            [s, l, pid] if *s == slot
                && *l == launch
                && digits(pid)
                && !pid.starts_with('0')
                && pid.parse::<u32>().is_ok()
        )
}

// One journal folded into task records, as a registered session and as an
// ended archive, then rendered, and its lines split at a fuzz-chosen point
// into a trimmed region and a kept window for the trim's task pass. Each line
// is one `events.jsonl` record; a line the journal parser refuses is skipped.
// No input may panic, the fold is a function of its records, an ended source
// has no open task, a duration is never negative, the report renders, and
// the trim pass marks only dropped lines no
// other rule kept, never more than its budget. A served model stands only on
// a segment a fact states it for, as [`stated`] spells out.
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
            for (at, segment) in task.segments.iter().enumerate() {
                if let Some(served) = &segment.served {
                    assert!(
                        stated(&events, read, at, &served.model),
                        "a served model no fact states for its launch: {served:?}"
                    );
                }
            }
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
    let _ = std::hint::black_box(render_text(&report));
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
