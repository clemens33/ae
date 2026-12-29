//! The start size check for Codex. Its slim start is smaller than the one of Claude, so its limit is
//! 20,000 tokens. ae reads the first request from the rollout: the first count that has a usage.
//!
//! The session, its panes and its watchdog are those of `slim_watch_spec.rs`. All seats stand in
//! one session, so the silent ones stay unnamed in the same cycles that tell the others.

use super::{Size, Worker, World, assert_told, conversation, edit_once};

/// One request as Codex counts it: all its input tokens, and how many of them came from the cache.
type Count = [u64; 2];

/// The row that Codex writes behind a request. `sum` is the input of the whole conversation so far.
fn counted([input, cached]: Count, sum: u64) -> String {
    let usage = |input: u64| {
        format!(
            r#"{{"input_tokens":{input},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":9,"reasoning_output_tokens":0,"total_tokens":{}}}"#,
            input + 9
        )
    };
    let info = format!(
        r#"{{"total_token_usage":{},"last_token_usage":{},"model_context_window":272000}}"#,
        usage(sum),
        usage(input)
    );
    row(&info)
}

/// A count with this `info`. Codex writes `null` there as long as it knows only the limits.
fn row(info: &str) -> String {
    format!(
        "{{\"timestamp\":\"2025-10-07T22:50:31.000Z\",\"type\":\"event_msg\",\
         \"payload\":{{\"type\":\"token_count\",\"info\":{info},\"rate_limits\":null}}}}\n"
    )
}

/// The rollout of conversation `id`: its first rows, then `rows`.
fn rollout(id: &str, rows: &str) -> String {
    format!(
        "{{\"timestamp\":\"2025-10-07T22:50:29.000Z\",\"type\":\"session_meta\",\
         \"payload\":{{\"id\":\"{id}\",\"cwd\":\"/work\",\"cli_version\":\"0.180.0\"}}}}\n\
         {{\"timestamp\":\"2025-10-07T22:50:30.000Z\",\"type\":\"turn_context\",\
         \"payload\":{{\"model\":\"gpt-6.2-sol\"}}}}\n{rows}"
    )
}

/// The workers of the session: name, form, and the rows of the rollout if there is one.
fn workers() -> Vec<Worker> {
    let grown = [
        counted([17_665, 9_000], 17_665),
        counted([90_000, 80_000], 107_665),
    ];
    let late = [
        row("null"),
        counted([22_311, 4_000], 22_311),
        counted([15_000, 14_000], 37_311),
    ];
    // The client died while it wrote a count, and one count has no number.
    let broken = [
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"in\n".to_owned(),
        row(r#"{"last_token_usage":{"input_tokens":"many"}}"#),
        counted([23_500, 0], 23_500),
    ];
    [
        ("anvil", Some("on"), Some(late.concat())),
        ("bellows", Some("bare"), Some(counted([20_001, 0], 20_001))),
        // The limit itself is allowed. The tokens from the cache are part of the input.
        (
            "chisel",
            Some("on"),
            Some(counted([20_000, 15_000], 20_000)),
        ),
        ("dowel", Some("on"), Some(grown.concat())),
        ("easel", None, Some(counted([90_000, 0], 90_000))),
        ("funnel", Some("on"), Some(broken.concat())),
        ("gimlet", Some("on"), Some(row("null"))),
        ("hammer", Some("on"), None),
    ]
    .into_iter()
    .enumerate()
    .map(|(at, (name, form, rows))| Worker {
        name,
        client: "codex",
        form,
        talk: rows.map(|rows| rollout(&conversation("codex", at, 0), &rows)),
    })
    .collect()
}

/// X10. Kills: the limit of Claude, a check of normal seats, of a later request or of the sum, a
/// cache that counts twice, a check that gives up at a row without a usage or before the first
/// request has ended, a notice in each cycle, and one more after a restart of the watchdog.
#[test]
fn a_slim_codex_start_above_20000_tokens_is_told_to_the_lead_once() {
    let world = World::new("thin-cxsize", &workers());
    let assert_all = |anvil: &[u64], later: [&[u64]; 2]| {
        for (seat, starts) in [
            ("anvil", anvil),
            ("bellows", &[20_001]),
            ("chisel", &[]),
            ("dowel", &[]),
            ("easel", &[]),
            ("funnel", &[23_500]),
            ("gimlet", later[0]),
            ("hammer", later[1]),
        ] {
            let sizes: Vec<Size> = starts.iter().map(|tokens| [*tokens, 0, 0]).collect();
            assert_told(&world, seat, &sizes);
        }
    };
    let heard = |seats: &[&str]| seats.iter().all(|seat| !world.told(seat).is_empty());

    let mut watch = world.watchdog("thin-cxsize-a");
    let first = watch
        .stepper
        .step_until(|| heard(&["anvil", "bellows", "funnel"]));
    assert!(first.is_some(), "the lead hears of three: {}", world.said());
    watch.stepper.steps(3);
    assert_all(&[22_311], [&[], &[]]);

    // Two first requests end while the watchdog runs.
    for (at, tokens) in [(6, 24_000), (7, 25_000)] {
        let id = conversation("codex", at, 0);
        let talk = rollout(&id, &counted([tokens, 0], tokens));
        world.writes("codex", &id, &talk);
    }
    let later = watch.stepper.step_until(|| heard(&["gimlet", "hammer"]));
    assert!(later.is_some(), "the lead hears of both: {}", world.said());
    watch.stepper.steps(3);
    assert_all(&[22_311], [&[24_000], &[25_000]]);
    drop(watch);

    // After a restart, only a new conversation is told.
    let [old, new] = [0, 1].map(|number| conversation("codex", 0, number));
    let talk = rollout(&new, &counted([20_500, 0], 20_500));
    world.writes("codex", &new, &talk);
    let known = |id: &str| format!("harness_session.spawned.0={id}\n");
    world.write_meta(&edit_once(&world.meta(), &known(&old), &known(&new)));
    let mut watch = world.watchdog("thin-cxsize-b");
    let again = watch.stepper.step_until(|| world.told("anvil").len() > 1);
    assert!(again.is_some(), "a new conversation: {}", world.said());
    watch.stepper.steps(3);
    assert_all(&[22_311, 20_500], [&[24_000], &[25_000]]);
}
