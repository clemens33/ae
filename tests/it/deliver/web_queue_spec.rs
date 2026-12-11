//! Queue custody through the authenticated listener and the target's real input wire.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::net::TcpStream;
use std::time::Duration;

use ae::json::Value;
use ae::web::claim::Lookup;
use ae::web::send::Flow;

use super::super::clear_count;
use super::{
    CARRY_WAIT, Cut, Draft, EXPIRED, Pause, Reply, Rig, SOCKET_WAIT, TestClock, Web,
    await_evidence, confirmed, framed_role_rig, lookup, openings, post, post_wire, send_wire, text,
};

const BUSY: &str = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");
const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const PASTE: &[u8] = b"\x1b[200~";

fn frame(rig: &Rig, contents: &str) {
    fs::write(rig.scratch.join("control"), contents)
        .unwrap_or_else(|error| panic!("draw fixture frame: {error}"));
    rig.frame_barrier();
}

fn wait_row(web: &Web, draft: &Draft, state: &str, words: &str) -> Reply {
    await_evidence(Duration::from_secs(10), || {
        let reply = web.submit(draft);
        assert_eq!(
            reply.status,
            202,
            "wanted {words}: {}",
            reply.value.render()
        );
        (reply.value.get_str("state") == Some(state)
            && reply
                .value
                .get_str("words")
                .is_some_and(|got| got.starts_with(words)))
        .then_some(reply)
    })
    .unwrap_or_else(|| panic!("listener never showed {state} {words:?}"))
}

fn queued(web: &Web, draft: &Draft, ahead: usize, class: &str) -> String {
    let words = format!("queued ({ahead} ahead, waiting: {class})");
    let reply = wait_row(web, draft, "queued", &words);
    reply.expect(202, "words", &words);
    let id = text(&reply.value, "id");
    assert!(ae::tracked::is_request_id(id), "invalid ask id {id}");
    id.to_owned()
}

fn outcome(web: &Web, draft: &Draft) -> Reply {
    await_evidence(CARRY_WAIT, || {
        let reply = web.submit(draft);
        (reply.status != 202).then_some(reply)
    })
    .unwrap_or_else(|| panic!("draft did not settle: {:?}", draft.body))
}

fn puts(rig: &Rig) -> usize {
    rig.wire()
        .windows(PASTE.len())
        .filter(|part| *part == PASTE)
        .count()
}

fn control(draft: &Draft, step: Option<&str>) -> Value {
    let mut fields = vec![("nonce", Value::str(draft.nonce.as_str()))];
    if let Some(step) = step {
        fields.push(("step", Value::str(step)));
    }
    Value::obj(fields)
}

fn withdraw(web: &Web, draft: &Draft) -> Reply {
    post(web.addr, "/api/withdraw", &control(draft, None), &web.token)
}

fn retry(web: &Web, draft: &Draft, step: &str) -> Reply {
    post(
        web.addr,
        "/api/retry",
        &control(draft, Some(step)),
        &web.token,
    )
}

fn protected(web: &Web, path: &str, body: &Value) {
    let request = post_wire(web.addr, path, body, &web.token);
    let foreign_host = request.replacen(&format!("Host: {}", web.addr), "Host: wrong.invalid", 1);
    send_wire(web.addr, &foreign_host).expect(421, "error", "wrong host");
    let foreign_origin = request.replacen(
        &format!("Origin: http://{}", web.addr),
        "Origin: https://wrong.invalid",
        1,
    );
    send_wire(web.addr, &foreign_origin).expect(403, "error", "wrong origin");
    assert_eq!(post(web.addr, path, body, "").status, 401);
}

fn stage(web: &Web, draft: &Draft) {
    web.submit(draft).expect(202, "state", "queued");
}

#[test]
fn five_busy_drafts_keep_one_id_claim_only_at_input_and_paste_in_order() {
    let rig = framed_role_rig("wqfifo", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let drafts = ["first", "second", "third", "fourth", "fifth"]
        .map(|word| web.draft(&route, &format!("web FIFO {word} witness")));
    let mut ids = Vec::new();
    for (ahead, draft) in drafts.iter().enumerate() {
        stage(&web, draft);
        ids.push(queued(&web, draft, ahead, "busy"));
    }
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), 5);
    for draft in &drafts {
        assert!(matches!(lookup(&rig, draft), Lookup::Absent));
    }
    assert!(openings(&rig).is_empty());
    assert!(rig.wire().is_empty(), "busy frame received input");

    frame(&rig, IDLE);
    clock.advance(10);
    for (draft, id) in drafts.iter().zip(&ids) {
        let receipt = outcome(&web, draft);
        assert_eq!(&confirmed(&receipt, &rig), id);
        assert_eq!(web.submit(draft).value, receipt.value);
        assert!(matches!(lookup(&rig, draft), Lookup::Known(claim) if &claim.id == id));
    }
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    let mut offset = 0;
    for (draft, id) in drafts.iter().zip(&ids) {
        let line = format!("REQUEST {id} from human:chat: {}", draft.body);
        assert_eq!(wire.matches(&line).count(), 1, "{wire:?}");
        let found = wire[offset..]
            .find(&line)
            .unwrap_or_else(|| panic!("missing ordered input {line:?}: {wire:?}"));
        offset += found + line.len();
    }
    assert_eq!(puts(&rig), 5);
    assert_eq!(rig.enter_count(), 5);
    assert_eq!(openings(&rig), ids);
}

#[test]
fn a_closed_http_connection_during_the_attempt_does_not_add_a_paste() {
    let rig = framed_role_rig("wqclose", IDLE);
    let (hooks, pause) = Pause::at(Cut::BeforeInput);
    let web = Web::with_hook(&rig, &TestClock::new(), hooks);
    let cut = pause;
    let draft = web.draft(&web.route(&rig), "one disconnected web attempt");
    let mut connection = TcpStream::connect_timeout(&web.addr, SOCKET_WAIT)
        .unwrap_or_else(|error| panic!("connect real client: {error}"));
    connection
        .set_write_timeout(Some(SOCKET_WAIT))
        .unwrap_or_else(|error| panic!("bound the client write: {error}"));
    connection
        .write_all(post_wire(web.addr, "/api/send", &draft.json(), &web.token).as_bytes())
        .unwrap_or_else(|error| panic!("send the full draft before disconnecting: {error}"));
    let id = cut.reached();
    drop(connection);
    assert!(rig.wire().is_empty(), "the cut precedes first input");
    assert_eq!(web.submit(&draft).status, 202);
    cut.finish(Flow::Go);

    let receipt = outcome(&web, &draft);
    assert_eq!(confirmed(&receipt, &rig), id);
    assert_eq!(web.submit(&draft).value, receipt.value);
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [id]);
}

#[test]
fn withdrawal_at_the_claimed_cut_cannot_take_a_draft_from_the_worker() {
    let rig = framed_role_rig("wqowned", IDLE);
    let (hooks, pause) = Pause::at(Cut::Claimed);
    let web = Web::with_hook(&rig, &TestClock::new(), hooks);
    let cut = pause;
    let draft = web.draft(&web.route(&rig), "worker custody witness");
    assert_eq!(web.submit(&draft).status, 202);
    let id = cut.reached();
    let reading = web.submit(&draft);
    reading.expect(202, "state", "sending");
    reading.expect(202, "id", &id);
    withdraw(&web, &draft).expect(409, "error", "being delivered now");
    assert!(rig.wire().is_empty());
    cut.finish(Flow::Go);
    assert_eq!(confirmed(&outcome(&web, &draft), &rig), id);
    assert_eq!(puts(&rig), 1);
}

#[test]
fn a_waiting_withdrawal_survives_duplicate_posts_and_many_later_withdrawals() {
    let rig = framed_role_rig("wqretire", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let first = web.draft(&route, "first withdrawn draft must stay retired");
    stage(&web, &first);
    let id = queued(&web, &first, 0, "busy");
    protected(&web, "/api/withdraw", &control(&first, None));
    assert_eq!(queued(&web, &first, 0, "busy"), id);
    let retired = withdraw(&web, &first);
    retired.expect(200, "outcome", "refused");
    retired.expect(200, "words", "withdrawn");
    retired.expect(200, "id", &id);
    assert!(matches!(lookup(&rig, &first), Lookup::Absent));
    assert_eq!(web.submit(&first).value, retired.value);
    assert_eq!(web.submit(&first).value, retired.value);

    for number in 0..65 {
        let draft = web.draft(&route, &format!("later withdrawn draft {number}"));
        stage(&web, &draft);
        withdraw(&web, &draft).expect(200, "words", "withdrawn");
    }
    assert_eq!(web.submit(&first).value, retired.value);
    assert_eq!(withdraw(&web, &first).value, retired.value);
    assert_eq!(rig.enter_count(), 0);
    assert!(rig.wire().is_empty());
    assert!(openings(&rig).is_empty());
}

#[test]
fn waiting_draft_expires_on_restart_without_input_or_a_claim() {
    let rig = framed_role_rig("wqrestart", BUSY);
    let clock = TestClock::new();
    let first = Web::live(&rig, &clock, 0);
    let route = first.route(&rig);
    let draft = first.draft(&route, "waiting text from the closed listener");
    stage(&first, &draft);
    queued(&first, &draft, 0, "busy");
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    let port = first.addr.port();
    drop(first);

    frame(&rig, IDLE);
    let second = Web::live(&rig, &TestClock::new(), port);
    second.submit(&draft).expect(410, "error", EXPIRED);
    let fresh = second.draft(&second.route(&rig), "fresh send after restart");
    assert_ne!(fresh.nonce, draft.nonce);
    stage(&second, &fresh);
    let id = confirmed(&outcome(&second, &fresh), &rig);
    assert_eq!(openings(&rig), [id]);
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 1);
    assert!(!String::from_utf8_lossy(&rig.wire()).contains(&draft.body));
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
}

fn pause_pair(web: &Web, rig: &Rig, clock: &TestClock, draft: &Draft, after: &Draft) -> String {
    stage(web, draft);
    let id = queued(web, draft, 0, "busy");
    stage(web, after);
    queued(web, after, 1, "busy");
    frame(rig, IDLE);
    clock.advance(10);
    id
}

fn clear_target(rig: &Rig) {
    let before = clear_count(rig);
    assert!(rig.tmux(&["send-keys", "-t", &rig.pane, "C-u"]).0);
    assert!(
        await_evidence(SOCKET_WAIT, || (clear_count(rig) == before + 1)
            .then_some(()))
        .is_some(),
        "the fixture must process the operator clear before the next paste"
    );
    rig.frame_barrier();
}

#[test]
fn unknown_head_holds_its_lane_and_only_a_confirmed_retry_can_paste_again() {
    let rig = framed_role_rig("wqretry", BUSY);
    let show = rig.scratch.join("control.show-overview-paste");
    fs::remove_file(&show).unwrap_or_else(|error| panic!("hide the first notice: {error}"));
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let draft = web.draft(
        &route,
        &format!("oversized unknown witness {}", "x".repeat(8193)),
    );
    let after = web.draft(&route, "behind the paused unknown head");
    let id = pause_pair(&web, &rig, &clock, &draft, &after);
    let words = "paused: the message before may have landed (unknown)";
    wait_row(&web, &draft, "paused", words).expect(202, "id", &id);
    let later_id = queued(&web, &after, 1, "paused");
    assert!(
        matches!(lookup(&rig, &draft), Lookup::Known(claim) if claim.id == id && claim.outcome.is_none())
    );
    assert!(matches!(lookup(&rig, &after), Lookup::Absent));
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 0);
    assert!(openings(&rig).is_empty());

    protected(&web, "/api/retry", &control(&draft, Some("ask")));
    retry(&web, &draft, "confirm").expect(409, "error", &format!("{id} waits for no confirmation"));
    let ask = retry(&web, &draft, "ask");
    ask.expect(200, "state", "confirm");
    ask.expect(200, "id", &id);
    assert!(text(&ask.value, "words").contains("may paste a second copy"));
    retry(&web, &draft, "keep").expect(202, "state", "paused");
    wait_row(&web, &draft, "paused", words).expect(202, "id", &id);
    assert_eq!(queued(&web, &after, 1, "paused"), later_id);
    assert_eq!(puts(&rig), 1);

    clear_target(&rig);
    fs::write(show, []).unwrap_or_else(|error| panic!("show the confirmed notice: {error}"));
    retry(&web, &draft, "ask").expect(200, "state", "confirm");
    retry(&web, &draft, "confirm").expect(202, "id", &id);
    assert_eq!(confirmed(&outcome(&web, &draft), &rig), id);
    assert_eq!(confirmed(&outcome(&web, &after), &rig), later_id);
    assert_eq!(
        puts(&rig),
        3,
        "first paste, explicit retry, then the next draft"
    );
    assert_eq!(rig.enter_count(), 2);
    assert_eq!(openings(&rig), [id, later_id]);
}

#[test]
fn withdrawing_a_confirmed_retry_keeps_the_first_attempt_unknown() {
    let rig = framed_role_rig("wqretrywithdraw", BUSY);
    let show = rig.scratch.join("control.show-overview-paste");
    fs::remove_file(show).unwrap_or_else(|error| panic!("hide the first notice: {error}"));
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let draft = web.draft(
        &web.route(&rig),
        &format!("withdraw an unknown retry {}", "x".repeat(8193)),
    );
    stage(&web, &draft);
    let id = queued(&web, &draft, 0, "busy");
    frame(&rig, IDLE);
    clock.advance(10);
    wait_row(
        &web,
        &draft,
        "paused",
        "paused: the message before may have landed (unknown)",
    )
    .expect(202, "id", &id);
    assert_eq!(puts(&rig), 1);

    frame(&rig, BUSY);
    retry(&web, &draft, "ask").expect(200, "state", "confirm");
    retry(&web, &draft, "confirm").expect(202, "state", "queued");
    assert_eq!(queued(&web, &draft, 0, "busy"), id);
    let receipt = withdraw(&web, &draft);
    receipt.expect(200, "id", &id);
    receipt.expect(200, "outcome", "unknown");
    receipt.expect(200, "words", "withdrawn: it may have landed, not resent");
    assert_eq!(web.submit(&draft).value, receipt.value);
    assert_eq!(retry(&web, &draft, "ask").value, receipt.value);
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 0);
    assert!(openings(&rig).is_empty());
}

#[test]
fn uncertain_ask_refuses_retry_and_withdrawal_releases_the_next_draft() {
    let rig = framed_role_rig("wquncertain", BUSY);
    rig.arm_frame("onenter", IDLE);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let draft = web.draft(&route, "the first submit remains staged");
    let after = web.draft(&route, "after the withdrawn uncertain head");
    let id = pause_pair(&web, &rig, &clock, &draft, &after);
    let words = "paused: the message before may have landed (uncertain)";
    wait_row(&web, &draft, "paused", words).expect(202, "id", &id);
    let later_id = queued(&web, &after, 1, "paused");
    assert_eq!(openings(&rig), [id.as_str()]);
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 1, "the worker may press Enter only once");
    let reason =
        format!("an ask row for {id} exists; if it did not arrive, send it again as a new message");
    retry(&web, &draft, "ask").expect(409, "error", &reason);
    assert_eq!(queued(&web, &after, 1, "paused"), later_id);

    clear_target(&rig);
    let removed = withdraw(&web, &draft);
    removed.expect(200, "outcome", "unknown");
    removed.expect(200, "words", "withdrawn: it may have landed, not resent");
    assert_eq!(web.submit(&draft).value, removed.value);
    assert_eq!(confirmed(&outcome(&web, &after), &rig), later_id);
    assert_eq!(puts(&rig), 2);
    assert_eq!(rig.enter_count(), 2);
    assert_eq!(openings(&rig), [id, later_id]);
}
