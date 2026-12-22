//! AT5, AT6, AT7, AT24, Lead ruling R-T3-1, horizon monotonicity, clock-back hold,
//! and owed-no bounds.

use std::fs;
use std::time::Duration;

use crate::json::Value;
use crate::teams::{Cycle, Halt, Notice, Worker, parse_halt};
use crate::telegram::inbound::{Refusal, Submitted};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FOREIGN_USER, FakeEffects, FakeGateway,
    FakeWorld, LIST_TOOL, OTHER_CHANNEL, Scratch, app_item, cursor_for, reply_item, reply_list,
    reply_profile, reply_send, reply_tool_error, root_item, root_item_ts, system_item,
    user_and_app_item, with_field,
};

#[test]
fn at5_budget_crossing_21_pages_mid_scan_revive_and_growth_notice() {
    // A definite loopback connect failure can interrupt a cycle under load.
    // Require one uninterrupted attempt, with a fresh gateway and store if
    // such a failure occurs. Never retry a failed page-budget assertion.
    if !at5_budget_crossing_attempt() {
        assert!(
            at5_budget_crossing_attempt(),
            "a second Connect failure interrupted AT5"
        );
    }
}

fn at5_budget_crossing_attempt() -> bool {
    let scratch = Scratch::new("at5-21p");
    let mut replies = vec![reply_profile(FAKE_ACCOUNT)];
    for page in 1..=20_usize {
        let items = if page == 1 {
            vec![root_item(
                "root-p1",
                BASE_TIME,
                FAKE_ACCOUNT,
                "page one ask",
            )]
        } else {
            vec![]
        };
        let next = cursor_for(FAKE_TEAM, FAKE_CHANNEL, &format!("p{}", page + 1));
        replies.push(reply_list(items, true, Some(&next)));
    }
    // After revive, cycle 2 resumes at page 21, then cycle 3 starts a fresh scan (21 pages again).
    replies.push(reply_profile(FAKE_ACCOUNT));
    replies.push(reply_list(
        vec![root_item(
            "root-p21",
            BASE_TIME + 1,
            FAKE_ACCOUNT,
            "page twenty-one ask",
        )],
        false,
        None,
    ));
    for page in 1..=20_usize {
        let next = cursor_for(FAKE_TEAM, FAKE_CHANNEL, &format!("s2p{}", page + 1));
        replies.push(reply_list(vec![], true, Some(&next)));
    }
    replies.push(reply_list(vec![], false, None));

    let gw = FakeGateway::start(replies);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let c1 = worker.cycle(BASE_TIME + 5, &world, &effects);
    if at5_connect_interrupted(&scratch, &worker, &c1, BASE_TIME + 5) {
        return false;
    }
    assert_eq!(c1.asked, 1, "page 1 root asked in cycle 1");
    assert_eq!(gw.list_cursors().len(), 20, "cycle budget caps at 20 pages");
    drop(worker);

    // Revive mid-scan: must resume at page 21's exact cursor.
    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
        .expect("reopen worker");
    let c2 = revived.cycle(BASE_TIME + 65, &world, &effects);
    if at5_connect_interrupted(&scratch, &revived, &c2, BASE_TIME + 65) {
        return false;
    }
    assert_eq!(c2.asked, 1, "page 21 root asked after mid-scan revive");
    let expected_p21 = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "p21");
    assert_eq!(
        gw.list_cursors()[20].as_deref(),
        Some(expected_p21.as_str())
    );
    let growth_count = c1
        .notices
        .iter()
        .chain(c2.notices.iter())
        .filter(|n| matches!(n, Notice::Growth { pages } if *pages >= 20))
        .count();
    assert_eq!(
        growth_count, 1,
        "scan exceeding one cycle must emit Notice::Growth exactly once"
    );

    // Second 21-page scan starts fresh at cursor None and does not repeat the same growth step.
    let c3 = revived.cycle(BASE_TIME + 125, &world, &effects);
    if at5_connect_interrupted(&scratch, &revived, &c3, BASE_TIME + 125) {
        return false;
    }
    assert_eq!(gw.list_cursors()[21], None, "new scan starts at page 1");
    let c4 = revived.cycle(BASE_TIME + 185, &world, &effects);
    if at5_connect_interrupted(&scratch, &revived, &c4, BASE_TIME + 185) {
        return false;
    }
    assert!(
        !c3.notices
            .iter()
            .chain(c4.notices.iter())
            .any(|n| matches!(n, Notice::Growth { .. })),
        "same growth step must not repeat notice"
    );
    assert_eq!(
        effects.asks().len(),
        2,
        "both page 1 and page 21 asked once"
    );
    true
}

fn at5_connect_interrupted(scratch: &Scratch, worker: &Worker, cycle: &Cycle, now: i64) -> bool {
    if cycle.retry_after != Duration::from_secs(1) {
        return false;
    }
    let text = fs::read_to_string(scratch.state.join("halt")).expect("failure checkpoint");
    let halt = parse_halt(&text).expect("valid failure checkpoint");
    let [streak] = halt.streaks.as_slice() else {
        return false;
    };
    if streak.class != "connect" || streak.start != now {
        return false;
    }
    assert!(!worker.dead, "Connect does not kill the worker");
    assert!(!streak.told, "first Connect has no streak notice yet");
    assert!(halt.halts.is_empty(), "Connect does not halt the target");
    assert_eq!(halt.not_before, None, "Connect does not set a rate hold");
    true
}

#[test]
fn at5_page_ordering_ascending_and_mid_scan_checkpoint_crash() {
    let scratch = Scratch::new("at5-order");
    // Lexical order of createdDateTime is reversed relative to true UTC time (offsets + fractions).
    let p1 = vec![
        root_item_ts(
            "ord-3",
            "2026-12-20T11:00:10.000-01:00",
            FAKE_ACCOUNT,
            "third",
        ),
        root_item_ts("ord-2", "2026-12-20T12:00:05.900Z", FAKE_ACCOUNT, "second"),
        root_item_ts(
            "ord-1",
            "2026-12-20T13:00:05.100+01:00",
            FAKE_ACCOUNT,
            "first",
        ),
    ];
    let p2_cursor = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "ord-p2");
    let p2 = vec![root_item("ord-4", BASE_TIME + 40, FAKE_ACCOUNT, "fourth")];
    let ord5 = root_item("ord-5", BASE_TIME + 50, FAKE_ACCOUNT, "stationary fifth");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(p1.clone(), true, Some(&p2_cursor)),
            reply_list(p2.clone(), false, None),
            // Next scan reverses pages and adds a new stationary root `ord-5`.
            reply_list(p2, true, Some(&p2_cursor)),
            reply_list([p1, vec![ord5]].concat(), false, None),
        ],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    worker.crash_at(Crash::PageCheckpointed);
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    drop(worker);

    let texts: Vec<String> = effects.asks().into_iter().map(|a| a.text).collect();
    assert_eq!(
        texts,
        vec!["first", "second", "third"],
        "within a page, fractional/offset timestamps must sort by true UTC ascending"
    );

    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
        .expect("reopen worker");
    let c2 = revived.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(c2.asked, 1, "resumes at page 2 and asks ord-4");
    assert_eq!(gw.list_cursors()[1].as_deref(), Some(p2_cursor.as_str()));

    let c3 = revived.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        c3.asked, 1,
        "reordered second scan asks only new stationary root ord-5"
    );
    assert_eq!(effects.asks().len(), 5);
    assert_eq!(effects.asks()[4].text, "stationary fifth");
}

#[test]
fn r_t3_1_page_one_and_hostile_cursor_halt_target_immediately() {
    // Case (1): invalid_argument on page 1 (no cursor) -> target halt immediately.
    let s1 = Scratch::new("rt31-p1");
    let gw1 = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_tool_error(LIST_TOOL, "invalid_argument bad target")],
        vec![],
    );
    let mut w1 = Worker::open(s1.client(&gw1.endpoint), &s1.state, BASE_TIME).expect("open");
    let c1 = w1.cycle(
        BASE_TIME + 5,
        &FakeWorld::with_orch(&s1.root),
        &FakeEffects::new(),
    );
    assert!(c1.notices.contains(&Notice::Halt(Halt::Target)));
    assert!(w1.status().halts.contains(&Halt::Target));

    // Case (3): hostile cursor refused locally before any call -> target halt immediately.
    let s3 = Scratch::new("rt31-hostile");
    let bad_cur = cursor_for(FAKE_TEAM, OTHER_CHANNEL, "foreign");
    let gw3 = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![], true, Some(&bad_cur))],
        vec![],
    );
    let mut w3 = Worker::open(s3.client(&gw3.endpoint), &s3.state, BASE_TIME).expect("open");
    let c3 = w3.cycle(
        BASE_TIME + 5,
        &FakeWorld::with_orch(&s3.root),
        &FakeEffects::new(),
    );
    assert!(c3.notices.contains(&Notice::Halt(Halt::Target)));
    assert!(w3.status().halts.contains(&Halt::Target));
    assert_eq!(
        gw3.list_cursors().len(),
        1,
        "hostile cursor never sent on wire"
    );
}

#[test]
fn r_t3_1_cursor_expiry_restarts_once_and_counter_survives_revive() {
    let s2 = Scratch::new("rt31-cur");
    let cur = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "p2");
    let item1 = root_item("rt31-m1", BASE_TIME, FAKE_ACCOUNT, "stay idempotent");
    let mut c1_lists = vec![reply_list(vec![item1.clone()], true, Some(&cur))];
    for page in 2..20_usize {
        let next = cursor_for(FAKE_TEAM, FAKE_CHANNEL, &format!("p{}", page + 1));
        c1_lists.push(reply_list(vec![], true, Some(&next)));
    }
    // 20th page call hits budget AND returns invalid_argument with cursor -> reset to page 1.
    c1_lists.push(reply_tool_error(
        LIST_TOOL,
        "invalid_argument cursor expired",
    ));
    c1_lists.push(reply_list(vec![item1], true, Some(&cur)));
    c1_lists.push(reply_tool_error(
        LIST_TOOL,
        "invalid_argument cursor expired again",
    ));
    let gw2 = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        c1_lists,
        vec![],
    );
    let world2 = FakeWorld::with_orch(&s2.root);
    let effects2 = FakeEffects::new();
    let mut w2 = Worker::open(s2.client(&gw2.endpoint), &s2.state, BASE_TIME).expect("open");
    let first = w2.cycle(BASE_TIME + 5, &world2, &effects2);
    assert!(first.notices.contains(&Notice::CursorRestart));
    assert!(!w2.status().halts.contains(&Halt::Target));
    assert_eq!(effects2.asks().len(), 1);
    drop(w2);

    // Revive: restarted scan must call page 1 with cursor None, then page 2 with `cur` -> Target halt.
    let cursors_before = gw2.list_cursors().len();
    let mut w2_rev =
        Worker::open(s2.client(&gw2.endpoint), &s2.state, BASE_TIME + 20).expect("reopen");
    let second = w2_rev.cycle(BASE_TIME + 65, &world2, &effects2);
    let post_revive = &gw2.list_cursors()[cursors_before..];
    assert_eq!(post_revive.len(), 2);
    assert_eq!(
        post_revive[0], None,
        "cursor restart must reset to cursor None"
    );
    assert_eq!(post_revive[1].as_deref(), Some(cur.as_str()));
    assert_eq!(
        effects2.asks().len(),
        1,
        "restarted page 1 asks nothing twice"
    );
    assert!(second.notices.contains(&Notice::Halt(Halt::Target)));
    assert!(w2_rev.status().halts.contains(&Halt::Target));
}

/// Drive exactly one AT6 scan, allowing a short cycle to leave a continuation.
/// A failure notice or a dead worker is still a failure, even if a later
/// cycle could finish the scan.
fn at6_pass(
    worker: &mut Worker,
    world: &FakeWorld,
    effects: &FakeEffects,
    gw: &FakeGateway,
    start: i64,
    expected_asks: usize,
) {
    let window = worker.scan.scan;
    let before = gw.list_cursors().len();
    let mut cycles = Vec::new();
    for cycle_idx in 0..10_i64 {
        let cycle = worker.cycle(start + cycle_idx * 60, world, effects);
        assert!(
            !worker.is_dead()
                && cycle
                    .notices
                    .iter()
                    .all(|n| matches!(n, Notice::Growth { .. })),
            "AT6 window {window}, cycle {cycle_idx}: {cycle:?}; status {:?}; gateway requests {}",
            worker.status(),
            gw.requests().len()
        );
        cycles.push(cycle);
        if worker.scan.scan != window {
            break;
        }
    }
    assert_eq!(
        worker.scan.scan,
        window + 1,
        "AT6 window {window} must complete within 10 cycles: {cycles:?}; status {:?}; gateway requests {}",
        worker.status(),
        gw.requests().len()
    );
    let asked: usize = cycles.iter().map(|cycle| cycle.asked).sum();
    assert_eq!(
        asked,
        expected_asks,
        "AT6 window {window}: {cycles:?}; status {:?}; gateway requests {}",
        worker.status(),
        gw.requests().len()
    );
    // A reply lost after the FIFO consumed it must not skip a page of
    // either pass, even if the second pass asks nothing.
    let cursors = gw.list_cursors();
    let expected: Vec<_> = std::iter::once(None)
        .chain((0..99).map(|idx| {
            Some(cursor_for(
                FAKE_TEAM,
                FAKE_CHANNEL,
                &format!("p{window}-{idx}"),
            ))
        }))
        .collect();
    assert_eq!(
        &cursors[before..],
        expected.as_slice(),
        "AT6 window {window}: all 100 page cursors in order; {cycles:?}; gateway requests {}",
        gw.requests().len()
    );
}

#[test]
fn at6_5000_eligible_ids_deduped_and_evicted_below_horizon() {
    let scratch = Scratch::new("at6-5000");
    let mut pages = Vec::with_capacity(100);
    for page in 0..100_usize {
        let items: Vec<Value> = (0..50_usize)
            .map(|idx| {
                let n = page * 50 + idx;
                root_item(&format!("m-{n:04}"), BASE_TIME, FAKE_ACCOUNT, "bulk ask")
            })
            .collect();
        pages.push(items);
    }
    let mut replies = vec![reply_profile(FAKE_ACCOUNT)];
    for pass in 0..2_usize {
        for (idx, items) in pages.iter().enumerate() {
            let last = idx + 1 == pages.len();
            let cur =
                (!last).then(|| cursor_for(FAKE_TEAM, FAKE_CHANNEL, &format!("p{pass}-{idx}")));
            replies.push(reply_list(items.clone(), !last, cur.as_deref()));
        }
    }
    // Scan 3 (after +25h): empty scan evicts old seen ids; scan 4 returns m-0000 again -> stale.
    replies.push(reply_list(vec![], false, None));
    replies.push(reply_list(vec![pages[0][0].clone()], false, None));

    let gw = FakeGateway::start(replies);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");

    // All 5000 eligible roots are asked once.
    at6_pass(&mut worker, &world, &effects, &gw, BASE_TIME + 5, 5000);
    let seen_before = fs::read_to_string(scratch.state.join("seen")).expect("seen written");
    assert!(seen_before.lines().count() >= 5000);

    // None of the 5000 is asked twice. Start after even the longest pass 1.
    at6_pass(&mut worker, &world, &effects, &gw, BASE_TIME + 605, 0);

    // Advance > 24h so H passes BASE_TIME: seen set evicts old ids; returning m-0000 is stale.
    let later = BASE_TIME + 25 * 3600;
    let evict = worker.cycle(later, &world, &effects);
    assert_eq!(evict.asked, 0);
    let seen_after = fs::read_to_string(scratch.state.join("seen")).unwrap_or_default();
    assert!(
        seen_after.lines().count() < 100,
        "ids older than H must be evicted from seen"
    );

    let old_again = worker.cycle(later + 60, &world, &effects);
    assert_eq!(
        old_again.asked, 0,
        "evicted old message must never be asked again"
    );
    assert!(old_again.notices.contains(&Notice::Stale));
    assert!(scratch.stale_text().contains("m-0000"));
}

#[test]
fn at7_ineligible_senders_replies_stale_malformed_and_episode_lifetimes() {
    let scratch = Scratch::new("at7-elig");
    // At started=BASE_TIME and now=BASE_TIME+5, H = BASE_TIME - 600 (11:50:00Z).
    let exact_h = root_item_ts(
        "at-h-exact",
        "2026-12-20T12:50:00.000+01:00",
        FAKE_ACCOUNT,
        "exactly at horizon H",
    );
    let bad_ts = with_field(
        root_item("bad-ts-1", BASE_TIME, FAKE_ACCOUNT, "bad timestamp"),
        "createdDateTime",
        Value::str("not-a-date"),
    );
    let no_zone_ts = with_field(
        root_item("bad-ts-zone", BASE_TIME, FAKE_ACCOUNT, "missing zone"),
        "createdDateTime",
        Value::str("2026-12-20T12:00:00"),
    );
    let mixed = vec![
        exact_h,
        root_item("foreign-1", BASE_TIME, FOREIGN_USER, "from stranger"),
        app_item("app-1", BASE_TIME, "from bot"),
        system_item("sys-1", BASE_TIME),
        reply_item("reply-1", BASE_TIME, FAKE_ACCOUNT, "thread reply"),
        root_item("stale-1", BASE_TIME - 601, FAKE_ACCOUNT, "1s before H"),
        bad_ts,
        no_zone_ts,
    ];
    let mixed_again = vec![
        root_item("foreign-2", BASE_TIME + 10, FOREIGN_USER, "stranger 2"),
        app_item("app-2", BASE_TIME + 10, "bot 2"),
        root_item("stale-2", BASE_TIME - 3500, FAKE_ACCOUNT, "old 2"),
        with_field(
            root_item("bad-ts-2", BASE_TIME + 10, FAKE_ACCOUNT, "bad ts 2"),
            "createdDateTime",
            Value::str("still-bad"),
        ),
    ];
    // Episode 2 uses allowed user + application together to prove no-app independently of user.
    let mixed_ep2 = vec![
        root_item("foreign-3", BASE_TIME + 100, FOREIGN_USER, "stranger 3"),
        user_and_app_item("user-app-3", BASE_TIME + 100, FAKE_ACCOUNT, "owner + app"),
        root_item("stale-3", BASE_TIME - 3400, FAKE_ACCOUNT, "old 3"),
    ];
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(mixed, false, None),
            reply_list(mixed_again, false, None),
            reply_list(vec![], false, None),
            reply_list(mixed_ep2, false, None),
        ],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");

    let c1 = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(c1.asked, 1, "root created at exactly H must be admitted");
    assert_eq!(effects.asks()[0].text, "exactly at horizon H");
    assert_eq!(
        c1.posted, 0,
        "stale, foreign, application and malformed stay LOCAL"
    );
    for expected in [
        Notice::Foreign,
        Notice::Application,
        Notice::Stale,
        Notice::Malformed,
    ] {
        assert!(c1.notices.contains(&expected), "missing {expected:?}");
    }
    assert!(scratch.stale_text().contains("stale-1"));

    let c2 = worker.cycle(BASE_TIME + 65, &world, &effects);
    for suppressed in [
        Notice::Foreign,
        Notice::Application,
        Notice::Stale,
        Notice::Malformed,
    ] {
        assert!(!c2.notices.contains(&suppressed), "repeated {suppressed:?}");
    }
    let _ = worker.cycle(BASE_TIME + 125, &world, &effects);
    let c4 = worker.cycle(BASE_TIME + 185, &world, &effects);
    assert_eq!(c4.asked, 0, "allowed user + application must be refused");
    for reopened in [Notice::Foreign, Notice::Application, Notice::Stale] {
        assert!(c4.notices.contains(&reopened), "reopened {reopened:?}");
    }
    assert!(
        gw.sent_bodies().is_empty(),
        "none of AT7 classes posts to Teams"
    );
}

#[test]
fn at24_nonplain_bodies_refused_and_posted_once_per_episode() {
    let scratch = Scratch::new("at24-nonplain");
    let big_body = "a".repeat(20_000);
    let page1 = vec![
        with_field(
            root_item("np-att", BASE_TIME, FAKE_ACCOUNT, "has file"),
            "attachments",
            Value::Arr(vec![Value::obj([("id", Value::str("att-1"))])]),
        ),
        with_field(
            root_item("np-hosted", BASE_TIME, FAKE_ACCOUNT, "has image"),
            "hostedContents",
            Value::Arr(vec![Value::obj([("id", Value::str("hc-1"))])]),
        ),
        with_field(
            root_item("np-alert", BASE_TIME, FAKE_ACCOUNT, "has alert"),
            "grafanaAlerts",
            Value::Arr(vec![Value::obj([("title", Value::str("cpu"))])]),
        ),
        with_field(
            root_item("np-alert-t", BASE_TIME, FAKE_ACCOUNT, "truncated alert"),
            "grafanaAlertsTruncated",
            Value::Bool(true),
        ),
        root_item("np-nl", BASE_TIME, FAKE_ACCOUNT, "line1\nline2"),
        root_item("np-cap", BASE_TIME, FAKE_ACCOUNT, &big_body),
        root_item("np-empty", BASE_TIME, FAKE_ACCOUNT, "   "),
    ];
    let page3 = vec![root_item(
        "np-ep2",
        BASE_TIME + 200,
        FAKE_ACCOUNT,
        "two\nlines",
    )];
    let gw = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT),
        reply_list(page1, false, None),
        reply_send("sent-np-ep1"),
        reply_list(vec![], false, None),
        reply_list(page3, false, None),
        reply_send("sent-np-ep2"),
    ]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");

    let c1 = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(c1.asked, 0, "nonplain candidates must never be asked");
    assert_eq!(
        c1.posted, 1,
        "one Teams root for the whole nonplain episode"
    );
    assert!(
        c1.notices.is_empty(),
        "nonplain posts to Teams, not local notice"
    );

    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    let c3 = worker.cycle(BASE_TIME + 205, &world, &effects);
    assert_eq!(c3.asked, 0);
    assert_eq!(
        c3.posted, 1,
        "new episode after clean scan posts one new root"
    );
}

#[test]
fn horizon_monotonic_clock_back_hold_mid_scan_revive_and_owed_no_bounds() {
    let scratch = Scratch::new("clock-hold");
    let cur = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "clk-p2");
    let owed_item = root_item("clk-owed", BASE_TIME, FAKE_ACCOUNT, "retry me");
    let stale_after_h = root_item("clk-mid", BASE_TIME + 50, FAKE_ACCOUNT, "below advanced H");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![owed_item], true, Some(&cur)),
            reply_list(vec![stale_after_h], false, None),
        ],
        vec![reply_send("sent-owed-stale")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    effects.push_submit(Submitted::No(Refusal::Transient, "busy".to_owned()));

    // Cycle 1 persists H = BASE_TIME + 100 and last_now = advance_now at page 1 checkpoint.
    let advance_now = BASE_TIME + 24 * 3600 + 100;
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    worker.crash_at(Crash::PageCheckpointed);
    let _ = worker.cycle(BASE_TIME + 10, &world, &effects);
    drop(worker);

    // Reopen with lower `started` and move clock back > 60s from persisted last_now.
    let mut rev = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME - 3600,
    )
    .expect("reopen");
    let reqs_before = gw.requests().len();
    let asks_before = effects.asks().len();
    let held = rev.cycle(BASE_TIME - 100, &world, &effects);
    assert!(
        rev.status().clock_held,
        "clock back > 60s activates clock_held"
    );
    assert!(held.notices.contains(&Notice::ClockBack));
    assert_eq!(
        gw.requests().len(),
        reqs_before,
        "zero wire calls while clock-held"
    );
    assert_eq!(
        effects.asks().len(),
        asks_before,
        "owed-no must not retry while clock-held"
    );

    // Advance clock > 24h past owed_item.created: clock hold clears, H advances, owed-no stops.
    let resumed = rev.cycle(advance_now, &world, &effects);
    assert!(!rev.status().clock_held, "clock forward clears clock_held");
    assert_eq!(
        effects.asks().len(),
        asks_before,
        "owed-no below H never carries again"
    );
    assert_eq!(
        resumed.posted, 1,
        "owed-no below H posts one final-refused root"
    );
    assert!(
        resumed.notices.contains(&Notice::Stale),
        "item below advanced H is stale"
    );

    // Reopen with lower started and a small clock jitter (30s back, <= 60s): H never lowers.
    drop(rev);
    let jitter_item = root_item("clk-jitter", BASE_TIME + 90, FAKE_ACCOUNT, "still below H");
    gw.push_profile(reply_profile(FAKE_ACCOUNT));
    gw.push_list(reply_list(vec![jitter_item], false, None));
    let mut rev2 = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME - 7200,
    )
    .expect("reopen jitter");
    let c_jitter = rev2.cycle(advance_now - 30, &world, &effects);
    assert!(
        !rev2.status().clock_held,
        "30s jitter stays below 60s clock-back threshold"
    );
    assert_eq!(
        c_jitter.asked, 0,
        "persisted H is monotonic and never lowered"
    );
    assert!(scratch.stale_text().contains("clk-jitter"));
}
