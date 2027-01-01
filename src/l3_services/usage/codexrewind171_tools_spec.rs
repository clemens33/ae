//! codexrewind171 C1b. When a person edits an earlier message, Codex 0.180.0 writes on in a new
//! file, `rollout-<time>-<id>_<segment>.jsonl`, in the day folder of the edit. It repeats no row and
//! no call id of the first file (measured 1 January 2027). The tool counts hold the calls of both.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "owned fixture IO and assertions"
)]

use super::Reader;
use crate::tool_stats::{Ask, Caps, Cols, Filter, GapKind, Page, Scope, View};
use crate::tool_stats_fixture::{self as f, Fixture};

/// A segment id of an edit on 2026-09-13, five days after the day of [`f::C`].
const LATER: &str = "01a099fe-ae80-7000-8000-000000000001";

fn call(id: &str) -> String {
    f::codex_call(id, None, "read") + &f::codex_result(id)
}

/// The Tools page after one round of the reader.
fn counted(reader: &mut Reader) -> View {
    reader.round();
    for _ in 0..20_000 {
        if reader.step().is_none() {
            return reader.view(&Ask {
                page: Page::Tools,
                scope: Scope::All,
                filter: Filter::All,
            });
        }
    }
    panic!("the reader does not settle");
}

/// Kills: the first file alone, and a day list that ends the day after the id's day.
#[test]
fn codexrewind171_the_tool_counts_hold_the_calls_of_both_files() {
    let root = Fixture::new();
    let meta = root.meta("alpha", f::S, "codex", f::C, Some("work"), "store-a");
    root.live("alpha", &meta, "");
    root.codex("store-a", f::C, (call("one") + &call("two")).as_bytes());
    let day = root.store("store-a").join("sessions/2026/09/13");
    std::fs::create_dir_all(&day).expect("the day of the edit");
    let id = f::C;
    let head = format!(
        "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"history_base\":{{\"thread_id\":\"{id}\"}}}}}}\n"
    );
    let name = format!("rollout-2026-09-13T09-00-00-{id}_{LATER}.jsonl");
    std::fs::write(day.join(name), head + &call("three")).expect("the file of the edit");
    let mut reader = Reader::new(root.0.clone(), Some(root.home()), Caps::SLICE);
    let seen = counted(&mut reader);
    let Cols::Tool(cols) = seen.totals else {
        panic!("the Tools page: {:?}", seen.totals);
    };
    assert_eq!(cols.attempts, 3, "{:?}", seen.gaps);
    let bad = [GapKind::Conflict, GapKind::NotUnique, GapKind::Unreadable];
    assert!(
        !seen.gaps.iter().any(|line| bad.contains(&line.kind)),
        "{:?}",
        seen.gaps
    );
}
