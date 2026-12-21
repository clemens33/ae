//! Acceptance of the bounded list-window restart after a gateway cuts its
//! inner JSON result. The transport is real; only the gateway and chat effects
//! are external fixtures. All channel roots and identifiers are synthetic.

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use crate::json::{self, Value};
use crate::teams::{Failure, FailureKind, Halt, Notice, Op, OpenError, Worker};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FakeEffects, FakeGateway, FakeWorld,
    LIST_TOOL, RecordedRequest, Scratch, ScriptedReply, cursor_for, fnv64_hex, reply_list,
    reply_profile, reply_tool_error, root_item, with_field,
};

const CAP: usize = 20_000;
const BIG_ROOT_NOTE: &str = "a channel root is too large to read";

fn cursor(top: usize, offset: usize) -> String {
    // The continuation encodes both page size and position. Its opaque
    // percent escapes must make a byte-identical trip back to the gateway.
    cursor_for(
        FAKE_TEAM,
        FAKE_CHANNEL,
        &format!("{top}-{offset}%2Bopaque%3D"),
    )
}

fn list_wire(gateway: &FakeGateway) -> Vec<(i64, Option<String>)> {
    gateway
        .requests()
        .into_iter()
        .filter(|request| request.inner_tool() == Some(LIST_TOOL))
        .map(|request| {
            let args = request.inner_args().expect("list args");
            assert_eq!(args.get_str("team_id"), Some(FAKE_TEAM));
            assert_eq!(args.get_str("channel_id"), Some(FAKE_CHANNEL));
            let Some(Value::Num(top)) = args.get("top") else {
                panic!("missing numeric top");
            };
            (*top, args.get_str("cursor").map(ToOwned::to_owned))
        })
        .collect()
}

fn inner_text(text: impl Into<String>) -> ScriptedReply {
    ScriptedReply::SseResult { text: text.into() }
}

fn cut_text() -> &'static str {
    // A JSON prefix followed by an unescaped multiline truncation notice, with
    // no closing quote. Both copies of this text are wrapped by the fixture.
    "{\"items\":[{\"body\":\"partial\nOutput clipped.\nRemaining text omitted.\n"
}

fn channel_root(index: usize, extra_chars: usize) -> Value {
    with_field(
        root_item(
            &format!("root-{index:02}"),
            BASE_TIME,
            FAKE_ACCOUNT,
            &format!("owner ask {index:02}"),
        ),
        "unreadField",
        Value::str("é".repeat(extra_chars)),
    )
}

fn capped_reply(request: &RecordedRequest, items: &[Value]) -> ScriptedReply {
    let args = request.inner_args().expect("list args");
    let Some(Value::Num(top)) = args.get("top") else {
        panic!("missing numeric top");
    };
    let top = usize::try_from(*top).expect("nonnegative top");
    assert!((1..=50).contains(&top));
    let start = args.get_str("cursor").map_or(0, |continuation| {
        (1..items.len())
            .find(|&offset| continuation == cursor(top, offset))
            .expect("cursor must retain exact page size, position, and bytes")
    });
    let end = (start + top).min(items.len());
    let next = (end < items.len()).then(|| cursor(top, end));
    let page = reply_list(items[start..end].to_vec(), next.is_some(), next.as_deref());
    let ScriptedReply::SseResult { text } = page else {
        panic!("list reply must wrap inner text");
    };
    if text.chars().count() <= CAP {
        return inner_text(text);
    }
    // The cutoff falls inside the fixture's unread string field. Calibrate that
    // independently of the parser; preserve its prefix and append a raw note.
    let mut clipped: String = text.chars().take(CAP).collect();
    assert!(
        clipped.ends_with('é'),
        "cap must cut within the padded string"
    );
    clipped.push_str("\nOutput clipped.\nSome text omitted.\nNo closing quote.\n");
    inner_text(clipped)
}

fn capped_gateway(items: Vec<Value>) -> FakeGateway {
    let items = Arc::new(items);
    let replies = (0..100)
        .map(|_| {
            let items = Arc::clone(&items);
            ScriptedReply::WithRequest {
                reply: Box::new(move |request| capped_reply(request, &items)),
            }
        })
        .collect();
    FakeGateway::by_tool(
        (0..5).map(|_| reply_profile(FAKE_ACCOUNT)).collect(),
        replies,
        vec![],
    )
}

fn read_scan(scratch: &Scratch) -> Value {
    let text = fs::read_to_string(scratch.state.join("scan")).expect("scan saved");
    json::parse(&text).expect("scan JSON")
}

fn seen_ids(scratch: &Scratch) -> Vec<String> {
    fs::read_to_string(scratch.state.join("seen"))
        .expect("seen saved")
        .lines()
        .map(|line| {
            json::parse(line)
                .expect("seen row")
                .get_str("id")
                .expect("seen id")
                .to_owned()
        })
        .collect()
}

fn assert_roots_once(scratch: &Scratch, effects: &FakeEffects, count: usize) {
    let asks = effects.asks();
    let actual: BTreeSet<&str> = asks.iter().map(|ask| ask.text.as_str()).collect();
    let expected: BTreeSet<String> = (0..count).map(|i| format!("owner ask {i:02}")).collect();
    assert_eq!(
        asks.len(),
        count,
        "each owner root must be carried exactly once"
    );
    assert_eq!(
        actual,
        expected.iter().map(String::as_str).collect::<BTreeSet<_>>()
    );
    assert_eq!(
        asks.iter()
            .map(|ask| &ask.id)
            .collect::<BTreeSet<_>>()
            .len(),
        count
    );
    assert_eq!(
        seen_ids(scratch),
        (0..count)
            .map(|i| format!("root-{i:02}"))
            .collect::<Vec<_>>(),
        "every root has exactly one durable seen row"
    );
}

#[test]
fn cut_first_page_reduces_top_revives_and_finishes_every_root_once() {
    let scratch = Scratch::new("cut-page-revive");
    let gateway = capped_gateway((0..50).map(|i| channel_root(i, 2_400)).collect());
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    worker.crash_at(Crash::PageCheckpointed);
    for now in [BASE_TIME + 5, BASE_TIME + 65, BASE_TIME + 125] {
        let _ = worker.cycle(now, &world, &effects);
        if !effects.asks().is_empty() {
            break;
        }
    }
    assert_eq!(list_wire(&gateway), vec![(10, None), (5, None)]);
    assert_eq!(effects.asks().len(), 5, "cut page must carry nothing");
    let checkpoint = read_scan(&scratch);
    assert_eq!(checkpoint.get("top"), Some(&Value::Num(5)));
    assert_eq!(checkpoint.get("cut_restarts"), Some(&Value::Num(1)));
    drop(worker);

    let mut worker = Worker::open(
        scratch.client(&gateway.endpoint),
        &scratch.state,
        BASE_TIME + 130,
    )
    .expect("revive with reduced top");
    let _ = worker.cycle(BASE_TIME + 185, &world, &effects);
    let mut expected = vec![(10, None), (5, None)];
    expected.extend((5..50).step_by(5).map(|i| (5, Some(cursor(5, i)))));
    assert_eq!(
        list_wire(&gateway),
        expected,
        "resume exact reduced-size cursor"
    );
    assert_roots_once(&scratch, &effects, 50);
    let completed = read_scan(&scratch);
    assert_eq!(completed.get("top"), Some(&Value::Num(10)));
    assert_eq!(completed.get("cut_restarts"), Some(&Value::Num(0)));
    assert_eq!(completed.get("cursor"), Some(&Value::Null));
    assert_eq!(completed.get("scan"), Some(&Value::Num(1)));

    let _ = worker.cycle(BASE_TIME + 245, &world, &effects);
    assert_eq!(list_wire(&gateway)[expected.len()], (10, None));
    assert_roots_once(&scratch, &effects, 50);
    assert!(worker.status().halts.is_empty());
}

#[test]
fn cut_continuation_restarts_from_page_one_without_recarrying_disposed_roots() {
    let scratch = Scratch::new("cut-continuation");
    // Page one at top 10 fits. Page two does not; the same channel fits at 5.
    let gateway = capped_gateway(
        (0..20)
            .map(|i| channel_root(i, if i < 10 { 0 } else { 2_400 }))
            .collect(),
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(
        list_wire(&gateway),
        vec![
            (10, None),
            (10, Some(cursor(10, 10))),
            (5, None),
            (5, Some(cursor(5, 5))),
            (5, Some(cursor(5, 10))),
            (5, Some(cursor(5, 15))),
        ]
    );
    assert_roots_once(&scratch, &effects, 20);
    assert_eq!(read_scan(&scratch).get("scan"), Some(&Value::Num(1)));
    assert!(worker.status().halts.is_empty());
}

#[test]
fn a_root_that_does_not_fit_at_top_one_halts_once_and_never_completes_the_window() {
    let scratch = Scratch::new("cut-single-root");
    let gateway = capped_gateway(vec![channel_root(0, 22_000)]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(
        list_wire(&gateway),
        vec![(10, None), (5, None), (2, None), (1, None)]
    );
    assert_eq!(worker.status().halts, vec![Halt::Target]);
    let stalled = read_scan(&scratch);
    assert_eq!(stalled.get("scan"), Some(&Value::Num(0)));
    assert_eq!(stalled.get("top"), Some(&Value::Num(1)));
    assert_eq!(stalled.get("cut_restarts"), Some(&Value::Num(3)));
    assert!(effects.asks().is_empty());
    assert!(gateway.sent_bodies().is_empty());
    assert_eq!(scratch.alerts_text().matches(BIG_ROOT_NOTE).count(), 1);
    let calls = gateway.requests().len();
    drop(worker);

    let mut worker = Worker::open(
        scratch.client(&gateway.endpoint),
        &scratch.state,
        BASE_TIME + 10,
    )
    .expect("revive target halt");
    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    let _ = worker.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(worker.status().halts, vec![Halt::Target]);
    assert_eq!(
        gateway.requests().len(),
        calls,
        "durable target halt stops all calls"
    );
    assert_eq!(scratch.alerts_text().matches(BIG_ROOT_NOTE).count(), 1);
    assert!(effects.asks().is_empty());
}

#[test]
fn noncut_malformed_list_responses_keep_the_original_failure_policy() {
    let too_deep = format!("{{\"items\":{}", "[".repeat(64));
    for (tag, malformed) in [
        (
            "closed-control",
            "{\"items\":[{\"body\":\"a\nb\"}],\"truncated\":false}",
        ),
        ("closed-control-open-container", "{\"items\":[\"a\nb\""),
        ("bad-token", r#"{"items":[!"#),
        ("wrong-close", r#"{"items":[}"#),
        ("duplicate", r#"{"items":[],"items":[],"truncated":false}"#),
        ("bad-pair", r#"{"items":[],"truncated":true,"cursor":null}"#),
        ("depth", too_deep.as_str()),
        ("lone-low-surrogate", r#"{"items":["\udc00"#),
        ("bad-incomplete-hex", r#"{"items":["\uZ"#),
    ] {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT)],
            vec![inner_text(malformed), reply_list(vec![], false, None)],
            vec![],
        );
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = FakeEffects::new();
        let mut worker = Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME)
            .expect("open");
        let failure = worker.cycle(BASE_TIME + 5, &world, &effects);
        assert!(
            failure
                .notices
                .contains(&Notice::Failure(FailureKind::Malformed)),
            "{tag}"
        );
        assert_eq!(failure.retry_after, Duration::from_secs(1), "{tag}");
        assert_eq!(list_wire(&gateway), vec![(10, None)], "{tag}");
        assert!(worker.status().halts.is_empty(), "{tag}");
        let success = worker.cycle(BASE_TIME + 65, &world, &effects);
        assert_eq!(success.retry_after, Duration::from_secs(60), "{tag}");
        assert_eq!(list_wire(&gateway), vec![(10, None), (10, None)], "{tag}");
        assert!(!scratch.alerts_text().contains(BIG_ROOT_NOTE), "{tag}");
        assert!(effects.asks().is_empty(), "{tag}");
    }
}

#[test]
fn ordinary_unterminated_json_prefixes_also_restart_the_list_window() {
    for (tag, prefix) in [
        ("cut-string", r#"{"items":["text"#),
        ("cut-container", r#"{"items":["#),
        ("cut-literal", r#"{"items":[],"truncated":fal"#),
        ("cut-unicode", r#"{"items":["\u12"#),
        ("cut-escaped-quote", "{\"items\":[\"before\nafter\\\"tail"),
    ] {
        let scratch = Scratch::new(tag);
        let gateway = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT)],
            vec![inner_text(prefix), reply_list(vec![], false, None)],
            vec![],
        );
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = FakeEffects::new();
        let mut worker = Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME)
            .expect("open");
        let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
        assert_eq!(list_wire(&gateway), vec![(10, None), (5, None)], "{tag}");
        assert_eq!(
            read_scan(&scratch).get("scan"),
            Some(&Value::Num(1)),
            "{tag}"
        );
        assert!(worker.status().halts.is_empty(), "{tag}");
    }
}

#[test]
fn cut_inner_response_is_still_malformed_for_profile_and_send() {
    let scratch = Scratch::new("cut-other-calls");
    let gateway = FakeGateway::by_tool(
        vec![inner_text(cut_text()), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![inner_text(cut_text())],
    );
    let mut client = scratch.client(&gateway.endpoint);
    assert_eq!(
        client.check_account(),
        Err(Failure {
            kind: FailureKind::Malformed,
            phase: Op::Profile
        })
    );
    assert_eq!(
        client.send("synthetic outbound"),
        Err(Failure {
            kind: FailureKind::Malformed,
            phase: Op::Send
        })
    );
}

#[test]
fn the_invalid_argument_restart_bound_survives_a_cut_restart() {
    let scratch = Scratch::new("cut-invalid-argument-bound");
    let original = cursor(10, 1);
    let reduced = cursor(5, 1);
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![], true, Some(&original)),
            reply_tool_error(LIST_TOOL, "invalid_argument expired cursor"),
            inner_text(cut_text()),
            reply_list(vec![], true, Some(&reduced)),
            reply_tool_error(LIST_TOOL, "invalid_argument expired cursor again"),
        ],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(worker.status().halts, vec![Halt::Target]);
    assert_eq!(
        list_wire(&gateway),
        vec![
            (10, None),
            (10, Some(original)),
            (10, None),
            (5, None),
            (5, Some(reduced))
        ]
    );
    assert!(!scratch.alerts_text().contains(BIG_ROOT_NOTE));
}

#[test]
fn malformed_continuation_retries_its_exact_cursor_at_the_same_top() {
    let scratch = Scratch::new("malformed-continuation");
    let next = cursor(10, 1);
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![channel_root(0, 0)], true, Some(&next)),
            inner_text(r#"{"items":[],"truncated":true,"cursor":null}"#),
            reply_list(vec![channel_root(1, 0)], false, None),
        ],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let first = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert!(
        first
            .notices
            .contains(&Notice::Failure(FailureKind::Malformed))
    );
    assert_eq!(read_scan(&scratch).get("scan"), Some(&Value::Num(0)));
    assert_eq!(effects.asks().len(), 1);
    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        list_wire(&gateway),
        vec![(10, None), (10, Some(next.clone())), (10, Some(next))]
    );
    assert_roots_once(&scratch, &effects, 2);
    assert_eq!(read_scan(&scratch).get("scan"), Some(&Value::Num(1)));
}

#[test]
fn a_cut_continuation_discards_nonce_candidates_from_the_abandoned_paging_pass() {
    let scratch = Scratch::new("cut-candidates");
    let trigger = root_item("trigger", BASE_TIME, FAKE_ACCOUNT, "/list");
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![trigger], false, None)],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = worker.status().unresolved[0].clone();
    let next = cursor(10, 1);
    let listed = root_item(
        "candidate",
        BASE_TIME,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] echo"),
    );
    gateway.push_list(reply_list(vec![listed], true, Some(&next)));
    gateway.push_list(inner_text(cut_text()));
    // The restart observes a different window: the candidate was edited or
    // removed by the time the new page one was read. A partial pass cannot
    // supply proof that the complete pass did not observe.
    gateway.push_list(reply_list(vec![], false, None));
    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        list_wire(&gateway),
        vec![(10, None), (10, None), (10, Some(next)), (5, None)]
    );
    assert_eq!(worker.status().unresolved, vec![nonce]);
    assert_eq!(read_scan(&scratch).get("scan"), Some(&Value::Num(2)));
    assert!(effects.asks().is_empty());
    assert_eq!(gateway.sent_bodies().len(), 1);
}

fn write_legacy_scan(
    scratch: &Scratch,
    continuation: Option<&str>,
    restart_used: bool,
    candidates: Vec<Value>,
) {
    // Canonical key order and value shape of the v.93 file, independent of
    // the current ScanState serializer. It has neither of the new fields.
    let scan = Value::obj([
        ("scan", Value::Num(1)),
        ("cursor", continuation.map_or(Value::Null, Value::str)),
        ("pages", Value::Num(i64::from(continuation.is_some()))),
        ("restart_used", Value::Bool(restart_used)),
        ("candidates", Value::Arr(candidates)),
        ("horizon", Value::Num(BASE_TIME - 100)),
        ("last_now", Value::Num(BASE_TIME + 505)),
        ("inflight", Value::Arr(vec![])),
        ("classes", Value::Arr(vec![])),
    ]);
    fs::write(scratch.state.join("scan"), format!("{}\n", scan.render())).expect("legacy scan");
}

#[test]
fn legacy_completed_scan_opens_page_one_at_ten_and_retains_its_horizon() {
    let scratch = Scratch::new("cut-legacy-null");
    let stale = root_item("stale", BASE_TIME - 200, FAKE_ACCOUNT, "too old");
    let genuine = channel_root(0, 0);
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![stale, genuine], false, None)],
        vec![],
    );
    drop(
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME)
            .expect("bootstrap"),
    );
    write_legacy_scan(&scratch, None, false, vec![]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = Worker::open(
        scratch.client(&gateway.endpoint),
        &scratch.state,
        BASE_TIME + 10,
    )
    .expect("legacy null cursor opens");
    let cycle = worker.cycle(BASE_TIME + 515, &world, &effects);
    assert_eq!(list_wire(&gateway), vec![(10, None)]);
    assert_eq!(effects.asks().len(), 1);
    assert_eq!(effects.asks()[0].text, "owner ask 00");
    assert!(
        cycle.notices.contains(&Notice::Stale),
        "legacy horizon stays in force"
    );
    let persisted = read_scan(&scratch);
    assert_eq!(persisted.get("horizon"), Some(&Value::Num(BASE_TIME - 100)));
    assert_eq!(persisted.get("top"), Some(&Value::Num(10)));
    assert_eq!(persisted.get("cut_restarts"), Some(&Value::Num(0)));
    assert_eq!(persisted.get("scan"), Some(&Value::Num(2)));
}

#[test]
fn legacy_open_cursor_restarts_but_keeps_seen_ledger_and_the_invalid_restart_bound() {
    let scratch = Scratch::new("cut-legacy-cursor");
    let trigger = root_item("trigger", BASE_TIME, FAKE_ACCOUNT, "/list");
    let old_cursor = cursor(50, 1);
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![trigger.clone()], false, None)],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = worker.status().unresolved[0].clone();
    let old_candidate = Value::obj([
        ("nonce", Value::str(&nonce)),
        ("ids", Value::Arr(vec![Value::str("old-candidate")])),
    ]);
    let listed = root_item(
        "old-candidate",
        BASE_TIME,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] echo"),
    );
    gateway.push_list(reply_list(vec![listed], true, Some(&old_cursor)));
    worker.crash_at(Crash::PageCheckpointed);
    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        read_scan(&scratch).get("candidates"),
        Some(&Value::Arr(vec![old_candidate.clone()]))
    );
    drop(worker);
    // The durable old-schema checkpoint represents a window that already used
    // its invalid_argument restart. Its original continuation was minted at 50.
    write_legacy_scan(&scratch, Some(&old_cursor), true, vec![old_candidate]);
    let ledger = scratch.state.join("ingress").join(fnv64_hex("trigger"));
    let pinned = fs::read(&ledger).expect("pinned trigger record");
    let prior_seen = seen_ids(&scratch);
    let calls = list_wire(&gateway).len();
    let fresh_cursor = cursor(10, 1);
    let stale = root_item("stale", BASE_TIME - 200, FAKE_ACCOUNT, "too old");
    gateway.push_list(reply_list(vec![trigger, stale], true, Some(&fresh_cursor)));
    gateway.push_list(reply_tool_error(
        LIST_TOOL,
        "invalid_argument expired cursor again",
    ));

    let mut worker = Worker::open(
        scratch.client(&gateway.endpoint),
        &scratch.state,
        BASE_TIME + 70,
    )
    .expect("legacy nonnull cursor opens");
    let cycle = worker.cycle(BASE_TIME + 515, &world, &effects);
    assert_eq!(
        &list_wire(&gateway)[calls..],
        &[(10, None), (10, Some(fresh_cursor))]
    );
    assert_eq!(
        worker.status().halts,
        vec![Halt::Target],
        "restart budget was already used"
    );
    assert_eq!(worker.status().unresolved, vec![nonce]);
    assert!(cycle.notices.contains(&Notice::Stale));
    assert_eq!(fs::read(ledger).expect("ledger retained"), pinned);
    let seen = seen_ids(&scratch);
    assert!(
        prior_seen.iter().all(|id| seen.contains(id)),
        "prior seen identities retained"
    );
    assert_eq!(gateway.sent_bodies().len(), 1, "no second send");
    assert!(effects.asks().is_empty());
    let persisted = read_scan(&scratch);
    assert_eq!(persisted.get("scan"), Some(&Value::Num(1)));
    assert_eq!(persisted.get("horizon"), Some(&Value::Num(BASE_TIME - 100)));
    assert_eq!(persisted.get("restart_used"), Some(&Value::Bool(true)));
    assert_eq!(persisted.get("candidates"), Some(&Value::Arr(vec![])));
    assert_eq!(persisted.get("top"), Some(&Value::Num(10)));
    assert_eq!(persisted.get("cut_restarts"), Some(&Value::Num(0)));
}

#[test]
fn inconsistent_durable_page_size_and_restart_count_refuse_the_open() {
    let scratch = Scratch::new("cut-invalid-checkpoint");
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![], false, None)],
        vec![],
    );
    let mut worker =
        Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = worker.cycle(
        BASE_TIME + 5,
        &FakeWorld::with_orch(&scratch.root),
        &FakeEffects::new(),
    );
    drop(worker);
    let canonical = read_scan(&scratch);
    assert_eq!(canonical.get("top"), Some(&Value::Num(10)));
    assert_eq!(canonical.get("cut_restarts"), Some(&Value::Num(0)));
    drop(
        Worker::open(
            scratch.client(&gateway.endpoint),
            &scratch.state,
            BASE_TIME + 10,
        )
        .expect("control: canonical new schema opens"),
    );
    let path = scratch.state.join("scan");
    for (top, restarts) in [(0, 0), (11, 0), (10, 1), (5, 0), (2, 3), (1, 4), (1, 0)] {
        let wrong = with_field(canonical.clone(), "top", Value::Num(top));
        let wrong = with_field(wrong, "cut_restarts", Value::Num(restarts));
        fs::write(&path, format!("{}\n", wrong.render())).expect("bad new checkpoint");
        assert!(
            matches!(
                Worker::open(
                    scratch.client(&gateway.endpoint),
                    &scratch.state,
                    BASE_TIME + 10
                ),
                Err(OpenError::Damaged)
            ),
            "inconsistent page size {top} and restart count {restarts}"
        );
    }
    assert_eq!(
        list_wire(&gateway),
        vec![(10, None)],
        "damaged state never reaches the gateway"
    );
}
