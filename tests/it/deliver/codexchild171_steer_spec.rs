//! codexchild171 (#171 C2), the other pin: a Codex main seat whose title ae pins through steering,
//! with the queue off. It holds for the view of a sub-agent too.

use super::*;

/// A thread that the bound conversation spawned a minute later.
const CHILD: &str = "01a27635-1b2c-7333-8444-5ab0a9e4cafe";

#[test]
fn codexchild171_a_steered_main_seat_holds_for_its_sub_agent() {
    let rig = web_rig("bs-child", Some("0.177.4"), &title_for(CHILD));
    let head = format!(
        "{{\"timestamp\":\"2026-12-14T20:18:41Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{CHILD}\",\"session_id\":\"{THREAD}\",\"parent_thread_id\":\"{THREAD}\",\"thread_source\":\"subagent\",\"source\":{{\"subagent\":{{\"thread_spawn\":{{\"parent_thread_id\":\"{THREAD}\",\"depth\":1}}}}}}}}}}\n"
    );
    fs::write(rollout_path(&rig, CHILD), head).expect("the rollout of the sub-agent");
    // The sub-agent is idle, so nothing but its view stands against a paste.
    fs::write(rig.scratch.join("control"), idle_frame(false)).expect("draw the idle sub-agent");
    rig.frame_barrier();
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    await_evidence(CARRY_WAIT, || {
        let response = web.submit(&draft);
        response.expect(202, "state", "queued");
        let words = response.value.get_str("words").unwrap_or_default();
        words.to_lowercase().contains("sub-agent").then_some(())
    })
    .expect("the queued draft names the sub-agent view");
    assert!(openings(&rig).is_empty());
    assert_no_input(&rig);
    let (back, why) = rig.tmux(&["select-pane", "-t", &rig.pane, "-T", &title_for(THREAD)]);
    assert!(back, "back in the main chat: {why}");
    clock.advance(10);
    assert!(read_paste(&rig, true).contains(BODY));
}
