//! codexrewind171 C1b. The start size of a slim worker is the first request of its conversation. A
//! file of an edit begins with what the conversation kept.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "owned fixture IO and assertions"
)]

use super::{Start, first_input};
use crate::tool::SlimSpec;

const ID: &str = "01a08046-1974-7352-ade3-81a786200795";
const EDIT: &str = "01a0805a-59c0-7000-8000-000000000001";

fn counted(input: u64) -> String {
    format!(
        "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{input}}}}}}}}}\n"
    )
}

#[test]
fn codexrewind171_the_start_size_is_that_of_the_first_file() {
    let root = std::env::temp_dir().join(format!("ae-slimedit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let day = root.join("sessions/2026/09/08");
    std::fs::create_dir_all(&day).expect("a day folder");
    let first = format!("rollout-2026-09-08T09-00-00-{ID}.jsonl");
    std::fs::write(day.join(first), counted(15_000)).expect("the first file");
    let edit = format!("rollout-2026-09-08T09-30-00-{ID}_{EDIT}.jsonl");
    std::fs::write(day.join(edit), counted(40_000)).expect("the file of the edit");
    let start = Start {
        name: "scout".into(),
        id: ID.into(),
        path: root.join("sessions"),
        strategy: SlimSpec::Codex,
        attempts: 0,
    };
    assert_eq!(first_input(&start), Some(15_000));
    let _ = std::fs::remove_dir_all(root);
}
