//! Queue custody through the authenticated listener and the target's real input wire.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::time::Duration;

use ae::json::Value;
use ae::web::claim::Lookup;
use ae::web::send::Flow;

use super::super::clear_count;
use super::{
    CARRY_WAIT, Cut, Draft, EXPIRED, Pause, Reply, Rig, SOCKET_WAIT, TestClock, Web,
    await_evidence, confirmed, connect, framed_role_rig, keep_bearer_through, lookup, openings,
    post, post_wire, send_wire, text,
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
    let mut connection = connect(web.addr);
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

fn lines(web: &Web) -> String {
    let reply = web.get("/api/lines");
    assert_eq!(reply.status, 200, "{}", reply.value);
    reply.value.render()
}

fn clear(web: &Web, draft: &Draft) -> Reply {
    let body = Value::obj([("line", Value::str(draft.claim_name()))]);
    protected(web, "/api/clear", &body);
    post(web.addr, "/api/clear", &body, &web.token)
}

#[test]
fn weblines162_an_accepted_line_is_private_and_withdraw_removes_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = framed_role_rig("wqprivate", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let draft = web.draft(&web.route(&rig), "private waiting words 🧭");
    stage(&web, &draft);
    queued(&web, &draft, 0, "busy");
    let path = rig.scratch.join("web/lines").join(draft.claim_name());
    let attrs = fs::metadata(&path).expect("line on accept");
    assert_eq!(attrs.permissions().mode() & 0o777, 0o600);
    let view = lines(&web);
    let name = draft.claim_name();
    let fields = [
        draft.body.as_str(),
        &draft.nonce,
        &name,
        "queued",
        "waiting: busy",
    ];
    for field in fields {
        assert!(view.contains(field), "{view}");
    }
    assert_eq!(clear(&web, &draft).status, 409);
    let host = web.addr;
    let get = format!("GET /api/lines HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let anonymous = send_wire(host, &get);
    assert_eq!(anonymous.status, 401);
    assert!(!anonymous.value.render().contains(&draft.body));
    withdraw(&web, &draft).expect(200, "words", "withdrawn");
    assert!(!lines(&web).contains(&draft.body));
    assert!(!path.try_exists().expect("check withdrawn line"));
    assert!(rig.wire().is_empty());
}

#[test]
fn weblines162_a_link_in_place_of_waiting_text_is_named_and_never_followed() {
    let rig = framed_role_rig("wqhostile", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "real retained body");
    stage(&web, &draft);
    let file = rig.scratch.join("web/lines").join(draft.claim_name());
    let elsewhere = rig.scratch.join("private");
    fs::rename(&file, &elsewhere).expect("move a valid record outside lines");
    std::os::unix::fs::symlink(&elsewhere, &file).expect("link a genuine record");
    drop(web);
    let fresh = Web::live(&rig, &TestClock::new(), 0);
    let view = lines(&fresh);
    assert!(view.contains("this kept line cannot be read"), "{view}");
    assert!(!view.contains(&draft.body), "{view}");
    assert!(view.contains(&draft.claim_name()), "{view}");
    assert!(file.is_symlink() && elsewhere.is_file());
}

fn seed_line(rig: &Rig, name: &str, draft: &Draft) {
    let dir = rig.scratch.join("web/lines");
    fs::create_dir_all(&dir).unwrap_or_else(|why| panic!("line directory: {why}"));
    let row = format!("{}\n{}", super::EPOCH, draft.json().render());
    fs::write(dir.join(name), row).unwrap_or_else(|why| panic!("restore kept bytes: {why}"));
}

#[test]
fn weblines162_prune_needs_proof_that_the_line_directory_is_safe() {
    use ae::web::claim;
    let rig = framed_role_rig("wqprunelink", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "keep proof through a linked directory");
    confirmed(&web.send(&draft), &rig);
    drop(web);
    let Lookup::Known(receipt) = lookup(&rig, &draft) else {
        panic!("missing sent claim")
    };
    let dir = rig.scratch.join("web/lines");
    let empty = rig.scratch.join("outside");
    fs::create_dir(&empty).expect("empty link target");
    fs::rename(&dir, rig.scratch.join("saved-lines")).expect("move line store aside");
    std::os::unix::fs::symlink(&empty, &dir).expect("link the line store");
    let claims = claim::Claims::open(&rig.scratch);
    let later = receipt.created + claim::KEEP + 1;
    claims.prune(later);
    assert!(matches!(lookup(&rig, &draft), Lookup::Known(_)));
    fs::remove_file(&dir).expect("unlink the line store");
    claims.prune(later);
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
}

#[test]
fn weblines162_a_bad_nonce_under_its_own_name_is_unreadable_even_after_expiry() {
    let rig = framed_role_rig("wqbadnonce", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let mut draft = web.draft(&web.route(&rig), "words behind a damaged nonce");
    let dir = rig.scratch.join("web/lines");
    fs::create_dir_all(&dir).expect("prepare line store");
    for bad in [String::new(), "g".repeat(ae::web::nonce::LEN)] {
        draft.nonce = bad;
        let name = draft.claim_name();
        let file = dir.join(&name);
        fs::write(&file, format!("1\n{}", draft.json().render())).expect("seed old line");
        let view = lines(&web);
        assert!(file.is_file() && view.contains(&name), "{view}");
        assert!(view.contains("this kept line cannot be read"), "{view}");
        assert!(!view.contains(&draft.body), "{view}");
    }
}

#[test]
fn weblines162_the_listener_refuses_the_513th_line_until_one_is_cleared() {
    let rig = framed_role_rig("wqlinecap", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let route = web.route(&rig);
    let mut prior = web.draft(&route, "kept from an earlier listener");
    for index in 0..511_u128 {
        prior.nonce = ae::web::nonce::mint(&[7; 32], 1, index.to_be_bytes());
        seed_line(&rig, &prior.claim_name(), &prior);
    }
    let last = web.draft(&route, "last visible line");
    stage(&web, &last);
    let extra = web.draft(&route, "stay in the composer");
    web.submit(&extra).expect(
        409,
        "error",
        "not sent: ae web could not keep this line: 512 lines are kept already, Clear some",
    );
    assert!(
        !rig.scratch
            .join("web/lines")
            .join(extra.claim_name())
            .exists()
    );
    assert!(lines(&web).contains(&last.body));
    assert_eq!(clear(&web, &prior).status, 200);
    stage(&web, &extra);
    assert!(lines(&web).contains(&extra.body));
}

#[test]
fn weblines162_a_renamed_line_cannot_claim_that_nothing_was_sent() {
    let rig = framed_role_rig("wqwrongid", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let route = web.route(&rig);
    let sent = web.draft(&route, "a real delivery");
    confirmed(&web.send(&sent), &rig);
    let wrong = web.draft(&route, "unused name").claim_name();
    seed_line(&rig, &wrong, &sent);
    let view = lines(&web);
    assert!(
        view.contains(&wrong) && view.contains("this kept line cannot be read"),
        "{view}"
    );
    assert!(!view.contains("never sent"), "{view}");
}

#[test]
fn weblines162_a_receipt_for_other_words_or_route_cannot_erase_the_line() {
    let rig = framed_role_rig("wqwrongbody", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let sent = web.draft(&web.route(&rig), "the delivered words");
    confirmed(&web.send(&sent), &rig);
    let mut other = sent.clone();
    other.body.push_str(" changed");
    let mut moved = sent.clone();
    moved.route = "b".repeat(64);
    assert_ne!(moved.route, sent.route);
    let name = sent.claim_name();
    for draft in [other, moved] {
        seed_line(&rig, &name, &draft);
        let view = lines(&web);
        assert!(
            view.contains(&name) && !view.contains("never sent"),
            "{view}"
        );
        assert!(rig.scratch.join("web/lines").join(&name).is_file());
    }
}

#[test]
fn weblines162_pruning_never_strands_a_line_beyond_the_first_page_without_its_claim() {
    use ae::web::{claim, nonce};
    let rig = framed_role_rig("wqprune", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let mut draft = web.draft(&web.route(&rig), "claim beyond the page");
    confirmed(&web.send(&draft), &rig);
    let Lookup::Known(mut receipt) = lookup(&rig, &draft) else {
        panic!("missing control receipt")
    };
    drop(web);
    receipt.outcome = None;
    let pending = claim::encode(&receipt);
    let claims = claim::Claims::open(&rig.scratch);
    let mut names = Vec::new();
    for index in 0..513_u128 {
        draft.nonce = nonce::mint(&[7; 32], receipt.created, index.to_be_bytes());
        let name = draft.claim_name();
        seed_line(&rig, &name, &draft);
        fs::write(rig.scratch.join("web/claims").join(&name), &pending).expect("pending claim");
        names.push(name);
    }
    assert!(claims.lines(receipt.created).len() <= 512);
    claims.prune(receipt.created + 604_801);
    for name in names {
        if rig.scratch.join("web/lines").join(&name).is_file() {
            assert!(matches!(claims.lookup(&name), Lookup::Known(_)), "{name}");
        }
    }
}

#[test]
fn weblines162_clear_never_crosses_a_linked_parent() {
    let rig = framed_role_rig("wqparent", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "foreign line");
    let root = rig.scratch.join("web");
    fs::create_dir_all(root.join("lines")).expect("prepare line store");
    let file = root.join("lines").join(draft.claim_name());
    fs::write(&file, "keep outside the listener").expect("seed foreign file");
    let outside = rig.scratch.join("elsewhere");
    fs::rename(&root, &outside).expect("move the parent");
    std::os::unix::fs::symlink(&outside, &root).expect("link the parent");
    let reply = clear(&web, &draft);
    assert!(outside.join("lines").join(draft.claim_name()).is_file());
    assert!(reply.status >= 400, "{}", reply.value.render());
}

#[test]
fn weblines162_clear_reports_an_unlink_failure() {
    let rig = framed_role_rig("wqnoclear", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "still on disk");
    let path = rig.scratch.join("web/lines").join(draft.claim_name());
    fs::create_dir_all(&path).expect("a directory cannot be unlinked as a file");
    assert!(lines(&web).contains(&draft.claim_name()));
    let reply = clear(&web, &draft);
    assert!(
        reply.status >= 400 && path.is_dir(),
        "{}",
        reply.value.render()
    );
}

#[test]
fn weblines162_an_old_timestamp_does_not_make_a_broken_line_disposable() {
    let rig = framed_role_rig("wqbadtime", BUSY);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "cut short");
    let root = rig.scratch.join("web/lines");
    fs::create_dir_all(&root).expect("prepare line store");
    let file = root.join(draft.claim_name());
    fs::write(&file, b"1\n{").expect("truncated line");
    let view = lines(&web);
    assert!(
        view.contains(&draft.claim_name()) && file.is_file(),
        "{view}"
    );
    assert!(view.contains("this kept line cannot be read"), "{view}");
}

#[test]
fn weblines162_an_unwritable_line_store_refuses_before_input() {
    let rig = framed_role_rig("wqnohold", IDLE);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let root = rig.scratch.join("web/lines");
    fs::create_dir_all(&root).expect("prepare line store");
    let draft = web.draft(&web.route(&rig), "canary for failed custody");
    fs::remove_dir(&root).expect("empty line store");
    fs::write(&root, "not a directory").expect("block the store");
    let reply = web.submit(&draft);
    assert_eq!(reply.status, 409, "{}", reply.value);
    let words = text(&reply.value, "error");
    assert!(
        words.starts_with("not sent: ae web could not keep this line:"),
        "{words}"
    );
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    assert!(rig.wire().is_empty());
}

#[test]
fn weblines162_waiting_draft_expires_on_restart_without_input_or_a_claim() {
    let rig = framed_role_rig("wqrestart", BUSY);
    let clock = TestClock::new();
    let first = Web::live(&rig, &clock, 0);
    let route = first.route(&rig);
    let draft = first.draft(&route, "waiting text from the closed listener");
    stage(&first, &draft);
    queued(&first, &draft, 0, "busy");
    let old = first.draft(&route, "retained until the deadline");
    stage(&first, &old);
    queued(&first, &old, 1, "busy");
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    let port = first.addr.port();
    drop(first);

    frame(&rig, IDLE);
    let second = Web::live(&rig, &TestClock::new(), port);
    let restored = lines(&second);
    assert!(
        restored.contains(&draft.body) && restored.contains("queued, never sent"),
        "{restored}"
    );
    second.submit(&draft).expect(410, "error", EXPIRED);
    let fresh = second.draft(&second.route(&rig), "fresh send after restart");
    assert_ne!(fresh.nonce, draft.nonce);
    stage(&second, &fresh);
    let id = confirmed(&outcome(&second, &fresh), &rig);
    let kept = lines(&second);
    assert!(
        kept.contains(&draft.body) && !kept.contains(&fresh.body),
        "{kept}"
    );
    let reply = clear(&second, &draft);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.value.get("cleared"), Some(&Value::Bool(true)));
    drop(second);
    let third = Web::live(&rig, &clock, port);
    let remaining = lines(&third);
    assert!(
        !remaining.contains(&draft.body) && remaining.contains(&old.body),
        "{remaining}"
    );
    drop(third);
    let file = rig.scratch.join("web/lines").join(old.claim_name());
    clock
        .wall
        .fetch_add(604_801, std::sync::atomic::Ordering::SeqCst);
    clock.advance(604_801);
    let week = Web::live(&rig, &clock, port);
    assert!(!lines(&week).contains(&old.body));
    assert!(!file.try_exists().expect("check expiry"));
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

/// The pane shows its frames alone, so a paste stays unseen until the test shows it.
fn frames_only(rig: &Rig) {
    fs::write(rig.scratch.join("control.frames-only"), [])
        .unwrap_or_else(|error| panic!("show the frames alone: {error}"));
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
    frames_only(&rig);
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
    frames_only(&rig);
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

/// Another window's writer lease, held with `record` as the note its holder
/// left. An attempt of the listener that has the lease for an instant is
/// waited out.
fn lease_noted(rig: &Rig, record: &[u8]) -> fs::File {
    let lease = await_evidence(CARRY_WAIT, || {
        ae::store::open(&rig.dir).console_writer().ok()
    })
    .unwrap_or_else(|| panic!("the writer lease never came free"));
    ae::store::SessionStore::console_writer_note(&lease, record)
        .unwrap_or_else(|error| panic!("note the lease holder: {error}"));
    lease
}

/// The chat admission, for the fixture that stands in for another window that
/// holds it alone once the lease is let go. A caller that must keep the pair
/// from ever being free takes it before it drops the lease.
fn admission_held(rig: &Rig) -> fs::File {
    await_evidence(CARRY_WAIT, || {
        ae::store::open(&rig.dir).console_admission_now().ok()
    })
    .unwrap_or_else(|| panic!("the chat admission never came free"))
}

fn bare_held(ahead: usize) -> String {
    format!("queued ({ahead} ahead, waiting: held)")
}

/// The row of a draft that waits `held`, once it says so, checked whole: the
/// bare words, and ` · held at <place>` after them only when `place` is given.
/// Returns the draft's id.
fn held_row(web: &Web, draft: &Draft, ahead: usize, place: Option<&str>) -> String {
    let bare = bare_held(ahead);
    let reply = wait_row(web, draft, "queued", &bare);
    let words = place.map_or_else(|| bare.clone(), |place| format!("{bare} · held at {place}"));
    reply.expect(202, "words", &words);
    text(&reply.value, "id").to_owned()
}

#[test]
fn a_draft_held_by_a_writer_lease_names_where_its_holder_sits() {
    let rig = framed_role_rig("wqheldat", IDLE);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    // The longest place a record may name: a 128-byte session, a 5-digit window.
    let place = format!("{}:12345", "s".repeat(128));
    let lease = lease_noted(&rig, format!("1 {} 12345\n", "s".repeat(128)).as_bytes());
    let draft = web.draft(&route, "wait for the window that writes");
    let after = web.draft(&route, "behind the draft that waits for it");
    stage(&web, &draft);
    let id = held_row(&web, &draft, 0, Some(&place));
    stage(&web, &after);
    let later = held_row(&web, &after, 1, Some(&place));
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    assert!(rig.wire().is_empty(), "a held lease received input");

    drop(lease);
    clock.advance(10);
    assert_eq!(confirmed(&outcome(&web, &draft), &rig), id);
    assert_eq!(confirmed(&outcome(&web, &after), &rig), later);
    assert_eq!(openings(&rig), [id, later]);
}

#[test]
fn a_holder_that_let_go_leaves_no_name_on_the_row() {
    let rig = framed_role_rig("wqheldgone", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), "the holder's record outlives it");
    let lease = lease_noted(&rig, b"1 work 2\n");
    stage(&web, &draft);
    let id = held_row(&web, &draft, 0, Some("work:2"));

    // The holder is gone and its record stays in the free lease: the admission
    // alone refuses now, and the next attempt's row names nobody. The admission
    // is taken while the lease is still held, so the listener never finds both
    // locks free between the two steps.
    let admission = admission_held(&rig);
    drop(lease);
    let bare = bare_held(0);
    let row = await_evidence(CARRY_WAIT, || {
        let reply = web.submit(&draft);
        assert_eq!(reply.status, 202, "{}", reply.value.render());
        (reply.value.get_str("words") == Some(bare.as_str())).then_some(reply)
    });
    row.unwrap_or_else(|| panic!("the row kept the name of a holder that is gone"))
        .expect(202, "id", &id);
    assert!(rig.wire().is_empty());
    drop(admission);
    assert_eq!(confirmed(&outcome(&web, &draft), &rig), id);
}

#[test]
fn a_record_that_does_not_read_names_nobody_on_the_row() {
    let rig = framed_role_rig("wqheldbad", IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let route = web.route(&rig);
    let long = format!("1 {} 2\n", "a".repeat(129));
    let records: [&[u8]; 10] = [
        b"",
        b"2 work 2\n",
        b"1 work 2",
        b"1 work 123456\n",
        b"1 work 2 3\n",
        b"1 <script>alert(1)</script> 2\n",
        b"1 wo\x1b[31mrk 2\n",
        b"\xff\xfe",
        long.as_bytes(),
        &[b'x'; 161],
    ];
    for (number, record) in records.into_iter().enumerate() {
        let lease = lease_noted(&rig, record);
        let draft = web.draft(&route, &format!("unreadable holder record {number}"));
        stage(&web, &draft);
        held_row(&web, &draft, 0, None);
        withdraw(&web, &draft).expect(200, "words", "withdrawn");
        drop(lease);
    }
    assert!(rig.wire().is_empty());
    assert!(openings(&rig).is_empty());
}

fn assert_expired(reply: &Reply, id: &str) {
    reply.expect(200, "id", id);
    reply.expect(200, "outcome", "refused");
    let words = text(&reply.value, "words");
    assert!(
        words.contains("expired") && words.contains("30 min"),
        "expected the draft's deadline reason: {words}"
    );
}

#[test]
fn an_expired_web_head_returns_its_receipt_and_the_younger_draft_sends_once() {
    let rig = framed_role_rig("wqdeadline", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let first = web.draft(&route, "the older web draft");
    // Its nonce is as old as the first one's. Only the time of acceptance
    // starts the admission deadline.
    let later = web.draft(&route, "the younger web draft");
    stage(&web, &first);
    let first_id = queued(&web, &first, 0, "busy");
    clock.advance(600);
    stage(&web, &later);
    let later_id = queued(&web, &later, 1, "busy");
    assert_ne!(first_id, later_id);

    clock.advance(1199);
    assert_eq!(queued(&web, &first, 0, "busy"), first_id);
    assert_eq!(queued(&web, &later, 1, "busy"), later_id);
    clock.advance(1);
    let returned = outcome(&web, &first);
    assert_expired(&returned, &first_id);
    assert_eq!(web.submit(&first).value, returned.value);
    assert_eq!(withdraw(&web, &first).value, returned.value);
    let queued_later = web.submit(&later);
    queued_later.expect(202, "state", "queued");
    queued_later.expect(202, "id", &later_id);
    assert!(text(&queued_later.value, "words").starts_with("queued (0 ahead,"));
    assert!(matches!(lookup(&rig, &first), Lookup::Absent));
    assert!(rig.wire().is_empty());
    assert!(openings(&rig).is_empty());

    frame(&rig, IDLE);
    clock.advance(300);
    let delivered = outcome(&web, &later);
    assert_eq!(confirmed(&delivered, &rig), later_id);
    assert_eq!(web.submit(&later).value, delivered.value);
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    assert_eq!(wire.matches(&later.body).count(), 1);
    assert!(!wire.contains(&first.body));
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [later_id]);
}

#[test]
fn an_untouched_follower_expires_while_its_unknown_head_keeps_custody() {
    let rig = framed_role_rig("wqtaildeadline", BUSY);
    let show = rig.scratch.join("control.show-overview-paste");
    fs::remove_file(&show).unwrap_or_else(|error| panic!("hide the first notice: {error}"));
    frames_only(&rig);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let first = web.draft(
        &route,
        &format!("unknown head at its deadline {}", "x".repeat(8193)),
    );
    let later = web.draft(&route, "untouched behind the unknown head");
    let paused = "paused: the message before may have landed (unknown)";
    stage(&web, &first);
    let first_id = queued(&web, &first, 0, "busy");
    frame(&rig, IDLE);
    clock.advance(10);
    wait_row(&web, &first, "paused", paused).expect(202, "id", &first_id);
    assert_eq!(puts(&rig), 1);

    clock.advance(590);
    stage(&web, &later);
    let later_id = queued(&web, &later, 1, "paused");
    fs::write(show, []).unwrap_or_else(|error| panic!("show the confirmed notice: {error}"));
    clear_target(&rig);
    clock.advance(1799);
    assert_eq!(queued(&web, &later, 1, "paused"), later_id);
    clock.advance(1);
    let receipt = outcome(&web, &later);
    assert_expired(&receipt, &later_id);
    assert_eq!(web.submit(&later).value, receipt.value);
    assert!(matches!(lookup(&rig, &later), Lookup::Absent));
    assert!(
        matches!(lookup(&rig, &first), Lookup::Known(claim) if claim.id == first_id && claim.outcome.is_none())
    );
    wait_row(&web, &first, "paused", paused).expect(202, "id", &first_id);

    let after = web.draft(&route, "eligible only after the head is withdrawn");
    stage(&web, &after);
    let after_id = queued(&web, &after, 1, "paused");
    assert_eq!(puts(&rig), 1);
    assert_eq!(rig.enter_count(), 0);
    assert!(openings(&rig).is_empty());
    let removed = withdraw(&web, &first);
    removed.expect(200, "id", &first_id);
    removed.expect(200, "outcome", "unknown");
    assert_eq!(web.submit(&first).value, removed.value);
    assert_eq!(confirmed(&outcome(&web, &after), &rig), after_id);
    assert_eq!(puts(&rig), 2);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [after_id]);
}

#[test]
fn duplicate_posts_and_withdraw_at_the_deadline_keep_one_fate() {
    let rig = framed_role_rig("wqdeadlinerace", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let draft = web.draft(&route, "one draft posted twice");
    let start = std::sync::Barrier::new(2);
    let id = std::thread::scope(|scope| {
        let duplicate = scope.spawn(|| {
            start.wait();
            web.submit(&draft)
        });
        start.wait();
        let reply = web.submit(&draft);
        reply.expect(202, "state", "queued");
        let id = text(&reply.value, "id");
        duplicate
            .join()
            .unwrap_or_else(|_| panic!("duplicate post panicked"))
            .expect(202, "id", id);
        id.to_owned()
    });
    clock.advance(600);
    let later = web.draft(&route, "a separate draft behind the duplicate posts");
    stage(&web, &later);
    let later_id = queued(&web, &later, 1, "busy");
    assert_ne!(id, later_id);

    let start = std::sync::Barrier::new(3);
    let (first, second, removed) = std::thread::scope(|scope| {
        let post = || {
            start.wait();
            web.submit(&draft)
        };
        let first = scope.spawn(post);
        let second = scope.spawn(post);
        clock.advance(1200);
        start.wait();
        let removed = withdraw(&web, &draft);
        (
            first
                .join()
                .unwrap_or_else(|_| panic!("first post panicked")),
            second
                .join()
                .unwrap_or_else(|_| panic!("second post panicked")),
            removed,
        )
    });
    removed.expect(200, "id", &id);
    removed.expect(200, "outcome", "refused");
    if text(&removed.value, "words") != "withdrawn" {
        assert_expired(&removed, &id);
    }
    for reply in [first, second] {
        match reply.status {
            200 => assert_eq!(reply.value, removed.value),
            202 => {
                reply.expect(202, "state", "queued");
                reply.expect(202, "id", &id);
            }
            status => panic!("unexpected post status {status}: {}", reply.value.render()),
        }
    }
    assert_eq!(web.submit(&draft).value, removed.value);
    assert_eq!(withdraw(&web, &draft).value, removed.value);
    let survivor = web.submit(&later);
    survivor.expect(202, "state", "queued");
    survivor.expect(202, "id", &later_id);
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    assert!(rig.wire().is_empty());
    assert!(openings(&rig).is_empty());
}

#[test]
fn the_expiry_receipt_survives_the_nonce_that_admitted_the_draft() {
    let rig = framed_role_rig("wqoldnonce", BUSY);
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let draft = web.draft(&route, "accepted near the end of its nonce life");
    let taken_back = web.draft(&route, "withdrawn after the end of its nonce life");
    keep_bearer_through(&web, &clock, 23 * 60 * 60 + 59 * 60);
    stage(&web, &draft);
    let id = queued(&web, &draft, 0, "busy");
    stage(&web, &taken_back);
    let taken_back_id = queued(&web, &taken_back, 1, "busy");
    clock.advance(1799);
    assert_eq!(queued(&web, &draft, 0, "busy"), id);
    let withdrawn = withdraw(&web, &taken_back);
    withdrawn.expect(200, "id", &taken_back_id);
    withdrawn.expect(200, "words", "withdrawn");
    web.submit(&taken_back).expect(410, "error", EXPIRED);
    clock.advance(1);
    let receipt = outcome(&web, &draft);
    assert_expired(&receipt, &id);
    assert_eq!(web.submit(&draft).value, receipt.value);
    clock.advance(1799);
    assert_eq!(web.submit(&draft).value, receipt.value);
    clock.advance(2);
    web.submit(&draft).expect(410, "error", EXPIRED);
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    assert!(rig.wire().is_empty());
}
