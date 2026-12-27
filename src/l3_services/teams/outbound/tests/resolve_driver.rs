//! Driver tests for `ae teams resolve`, beside the frozen specification: a
//! restart forfeits a clean count after a copy, a window that cannot rule out
//! a copy earns nothing, status shares the open's coherence checks, a sent id
//! whose settlement waits is reported pending, the owner lock's refusal texts,
//! and the audited actor. All inputs are synthetic.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::json::Value;
use crate::store;
use crate::teams::{
    CURSOR_FILE, Pumps, Settings, Worker, parse_nonce, parse_sent_ids, render_nonce,
    render_sent_ids,
};
use crate::telegram::routing::Seat;

use super::Crash;
use super::fixture::{
    ALPHA_SID, BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FakeGateway, FakeWorld, LIST_TOOL,
    OTHER_CHANNEL, RealSensorEffects, Scratch, ScriptedReply, append_chat, extract_nonce,
    make_session, reply_list, reply_profile, reply_send, reply_tool_error, root_item,
};

const FIRST: &str = "driver-outbound-private";

struct Bridge {
    scratch: Scratch,
    gateway: FakeGateway,
    settings: Settings,
    world: FakeWorld,
    effects: RealSensorEffects,
}

impl Bridge {
    fn new(tag: &str, send: ScriptedReply) -> Self {
        Self::after_profiles(tag, vec![], send)
    }

    /// As [`Bridge::new`], with `profiles` as the first account check replies.
    fn after_profiles(tag: &str, mut profiles: Vec<ScriptedReply>, send: ScriptedReply) -> Self {
        let scratch = Scratch::new(tag);
        profiles.extend((0..12).map(|_| reply_profile(FAKE_ACCOUNT)));
        let gateway = FakeGateway::by_tool(profiles, vec![], vec![send]);
        let settings = scratch.settings_all(&gateway.endpoint);
        let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
        let world = FakeWorld::with_sessions(vec![alpha], Seat::Vacant);
        Self {
            scratch,
            gateway,
            settings,
            world,
            effects: RealSensorEffects::new(),
        }
    }

    fn dir(&self) -> &Path {
        &self.world.sessions[0].dir
    }

    fn open(&self, started: i64) -> Worker {
        Worker::open(
            Scratch::client(&self.settings),
            &self.scratch.state,
            started,
        )
        .expect("open worker")
    }

    /// Dispatch one row's post and return its nonce; the worker stays open.
    /// A call lost before the post dispatches nothing and opens an outage that
    /// holds the row, so the pass is repeated behind the proof that closes it.
    /// A pass without an outage is never repeated.
    fn dispatch(&self) -> (Worker, String) {
        let mut worker = self.open(BASE_TIME);
        // Free control and owner locks, as a stopped bridge leaves them.
        for name in ["control.lock", "owner.lock"] {
            drop(store::lock(&self.scratch.state.join(name), Duration::ZERO).expect("lock"));
        }
        let mut pumps =
            Pumps::new(&self.scratch.state, &self.settings, BASE_TIME - 600).expect("pumps");
        append_chat(self.dir(), BASE_TIME + 1, "lead", FIRST);
        let config = self.scratch.config_path();
        for now in [5, 15, 25, 35].map(|after| BASE_TIME + after) {
            let _ = worker.proof_cycle(now, &self.world, &self.effects);
            let _ = pumps.pass(&mut worker, now, &self.world, &config);
            let status = worker.status();
            let dispatched =
                !self.gateway.sent_bodies().is_empty() || !status.unresolved.is_empty();
            if dispatched || status.reach.is_none() {
                break;
            }
        }
        let bodies = self.gateway.sent_bodies();
        assert_eq!(bodies.len(), 1, "one post: {:?}", worker.status());
        (worker, extract_nonce(&bodies[0]).expect("post nonce"))
    }

    fn scan(&self, worker: &mut Worker, now: i64, reply: ScriptedReply) {
        self.gateway.push_list(reply);
        let _ = worker.cycle(now, &self.world, &self.effects);
    }

    fn store_file(&self, name: &str) -> PathBuf {
        self.scratch.target_dir(&self.settings).join(name)
    }

    fn tail(&self, args: &[&str]) -> Vec<String> {
        let mut tail = vec![
            "--config".to_owned(),
            self.scratch.config_path().display().to_string(),
            "--home".to_owned(),
            self.scratch.home.display().to_string(),
        ];
        tail.extend(args.iter().map(|arg| (*arg).to_owned()));
        tail
    }

    fn command(&self, args: &[&str]) -> Output {
        run_at(&self.scratch.root, &self.tail(args))
    }

    fn resolve(&self, nonce: &str, words: &[&str]) -> Output {
        let mut args = vec!["resolve", nonce];
        args.extend_from_slice(words);
        self.command(&args)
    }

    fn status(&self) -> String {
        let output = self.command(&["status"]);
        assert_eq!(output.code, 0, "{}", output.err);
        output.out
    }

    /// The status row of `nonce`, from its clean count on.
    fn row(&self, nonce: &str) -> String {
        let status = self.status();
        let head = format!("    {nonce}  age 4m  owner row, session alpha  ");
        status
            .lines()
            .find_map(|line| line.strip_prefix(head.as_str()).map(ToOwned::to_owned))
            .unwrap_or_else(|| panic!("no row for {nonce}:\n{status}"))
    }

    fn audit(&self) -> Vec<String> {
        fs::read_to_string(self.scratch.state.join("alerts"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(" teams resolve "))
            .map(ToOwned::to_owned)
            .collect()
    }
}

struct Output {
    code: u8,
    out: String,
    err: String,
}

/// One lifecycle command under the state root `root`, with exactly `tail`.
fn run_at(root: &Path, tail: &[String]) -> Output {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = crate::teams_lifecycle::run_with_actor(
        root,
        tail,
        "orch/lead",
        BASE_TIME + 300,
        &mut out,
        &mut err,
    )
    .expect("lifecycle output");
    Output {
        code,
        out: String::from_utf8(out).expect("stdout"),
        err: String::from_utf8(err).expect("stderr"),
    }
}

impl Output {
    fn refused_with(&self, text: &str) {
        assert_ne!(self.code, 0, "{}\n{}", self.out, self.err);
        assert!(self.err.contains(text), "{text:?} not in {}", self.err);
    }
}

fn continuation(items: Vec<Value>) -> ScriptedReply {
    let cursor = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?p=next"
    );
    ScriptedReply::SseResult {
        text: Value::obj([
            ("items", Value::Arr(items)),
            ("truncated", Value::Bool(true)),
            ("cursor", Value::str(cursor)),
        ])
        .render(),
    }
}

fn cut() -> ScriptedReply {
    ScriptedReply::SseResult {
        text: "{\"items\":[{\"id\":\"cut".to_owned(),
    }
}

fn copy_of(nonce: &str, id: &str) -> Value {
    root_item(
        id,
        BASE_TIME + 8,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] {FIRST}"),
    )
}

/// `item` with `key` set to `value`, or without it when `value` is `None`.
fn with(item: Value, key: &str, value: Option<Value>) -> Value {
    let Value::Obj(mut fields) = item else {
        panic!("item object")
    };
    fields.retain(|(name, _)| name != key);
    if let Some(value) = value {
        fields.push((key.to_owned(), value));
    }
    Value::Obj(fields)
}

fn clean_row(count: u8, verdict: &str) -> String {
    format!("clean scans {count}/2  scan: {verdict}")
}

/// Two clean windows, then a page with a copy, then `restart` on the next
/// call: the count the copy contradicts is gone before the restart lands.
fn restart_after_a_copy(tag: &str, restart: ScriptedReply) {
    let bridge = Bridge::new(tag, ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    assert_eq!(bridge.row(&nonce), clean_row(2, "candidates 0"));
    worker.crash_at(Crash::PageCheckpointed);
    let copy = copy_of(&nonce, "copy-1");
    bridge.scan(&mut worker, BASE_TIME + 185, continuation(vec![copy]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(2, "candidates 1 (open scan)"));
    // The restart drops the copy; the fresh first page is checkpointed and
    // the run stops there.
    let mut worker = bridge.open(BASE_TIME + 186);
    worker.crash_at(Crash::PageCheckpointed);
    bridge.gateway.push_list(restart);
    bridge.scan(&mut worker, BASE_TIME + 245, continuation(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(0, "no complete scan yet"));
    bridge
        .resolve(&nonce, &["--not-sent"])
        .refused_with("0 of 2 clean scans");
    assert!(bridge.audit().is_empty());
    // The revived bridge completes the restarted traversal: its first credit.
    let mut worker = bridge.open(BASE_TIME + 250);
    bridge.scan(&mut worker, BASE_TIME + 305, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(1, "candidates 0"));
    bridge
        .resolve(&nonce, &["--not-sent"])
        .refused_with("1 of 2 clean scans");
}

#[test]
fn a_cut_restart_after_a_copy_forfeits_an_earlier_full_count() {
    restart_after_a_copy("driver-cut-forfeit", cut());
}

#[test]
fn a_refused_cursor_restart_after_a_copy_forfeits_an_earlier_full_count() {
    let refused = reply_tool_error(LIST_TOOL, "invalid_argument cursor expired");
    restart_after_a_copy("driver-cursor-forfeit", refused);
}

#[test]
fn a_window_that_cannot_rule_out_a_copy_earns_no_credit() {
    let bridge = Bridge::new("driver-hidden-copy", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    let foreign = |id: &str| root_item(id, BASE_TIME + 3, "foreign-user", "@alpha hello");
    let bodiless = |id: &str| {
        with(
            root_item(id, BASE_TIME + 3, FAKE_ACCOUNT, "x"),
            "body",
            None,
        )
    };
    let marked = format!("[ae {nonce}] {FIRST}");
    let hidden = [
        // An id the first window saw comes back without its body.
        vec![bodiless("seen-1")],
        // A page repeats an id; the repeat has no body.
        vec![foreign("repeat-1"), bodiless("repeat-1")],
        // A root without a type.
        vec![with(
            root_item("typeless", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "messageType",
            None,
        )],
        // A root without a sender.
        vec![with(
            root_item("senderless", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "from",
            Some(Value::Null),
        )],
        // An empty sender id.
        vec![with(
            root_item("empty-sender", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "from",
            Some(Value::obj([("user", Value::obj([("id", Value::str(""))]))])),
        )],
        // An empty type.
        vec![with(
            root_item("empty-type", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "messageType",
            Some(Value::str("")),
        )],
        // A reply field of the wrong shape.
        vec![with(
            root_item("odd-reply", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "replyToId",
            Some(Value::Bool(false)),
        )],
        // An application field of the wrong shape.
        vec![with(
            root_item("odd-app", BASE_TIME + 3, FAKE_ACCOUNT, &marked),
            "from",
            Some(Value::obj([
                ("user", Value::obj([("id", Value::str(FAKE_ACCOUNT))])),
                ("application", Value::Bool(false)),
            ])),
        )],
    ];
    bridge.scan(
        &mut worker,
        BASE_TIME + 65,
        reply_list(vec![foreign("seen-1")]),
    );
    assert_eq!(bridge.row(&nonce), clean_row(1, "candidates 0"));
    let mut now = BASE_TIME + 65;
    for (case, items) in hidden.into_iter().enumerate() {
        now += 60;
        bridge.scan(&mut worker, now, reply_list(items));
        assert_eq!(
            bridge.row(&nonce),
            clean_row(0, "no complete scan yet"),
            "case {case}"
        );
        now += 60;
        bridge.scan(&mut worker, now, reply_list(vec![]));
        assert_eq!(
            bridge.row(&nonce),
            clean_row(1, "candidates 0"),
            "case {case}"
        );
    }
    drop(worker);
    bridge
        .resolve(&nonce, &["--not-sent"])
        .refused_with("1 of 2 clean scans");
}

/// A root that one well-formed field excludes as a copy leaves its window
/// its credit: another sender's root that opens with the mark, a typeless
/// root of the account whose body has no mark, and marked items of the
/// account that a reply id, an application or another type excludes.
#[test]
fn a_window_of_excluded_roots_earns_its_credit() {
    let bridge = Bridge::new("driver-excluded", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    let marked = |id: &str| root_item(id, BASE_TIME + 3, FAKE_ACCOUNT, "[ae note] hello");
    let windows = [
        root_item("quoted", BASE_TIME + 3, "foreign-user", "[ae note] hello"),
        with(
            root_item("typeless-plain", BASE_TIME + 3, FAKE_ACCOUNT, "hello"),
            "messageType",
            None,
        ),
        with(marked("reply"), "replyToId", Some(Value::str("parent-1"))),
        with(
            marked("app"),
            "from",
            Some(Value::obj([
                ("user", Value::obj([("id", Value::str(FAKE_ACCOUNT))])),
                ("application", Value::obj([("id", Value::str("app-1"))])),
            ])),
        ),
        with(
            marked("event"),
            "messageType",
            Some(Value::str("systemEventMessage")),
        ),
    ];
    let mut now = BASE_TIME + 5;
    for (case, item) in windows.into_iter().enumerate() {
        now += 60;
        bridge.scan(&mut worker, now, reply_list(vec![item]));
        let count = if case == 0 { 1 } else { 2 };
        assert_eq!(
            bridge.row(&nonce),
            clean_row(count, "candidates 0"),
            "case {case}"
        );
    }
}

/// A restart forfeits only the count of an intent whose own copy the open
/// window holds: another nonce's candidate leaves the count standing, and
/// the restarted window then adds its credit.
#[test]
fn a_restart_keeps_a_count_that_no_own_copy_contradicts() {
    let bridge = Bridge::new("driver-restart-keeps", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    bridge.scan(&mut worker, BASE_TIME + 125, continuation(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(1, "candidates 0"));
    let (epoch, _) = nonce.split_once('-').expect("nonce epoch");
    let path = bridge.scratch.state.join("scan");
    let text = fs::read_to_string(&path).expect("scan file");
    let mut scan = crate::teams::parse_scan(&text).expect("scan parses");
    assert!(scan.pages > 0, "the window is open");
    scan.candidates = vec![(format!("{epoch}-zz"), vec!["other-copy".to_owned()])];
    let text = crate::teams::render_scan(&scan);
    assert!(
        crate::teams::parse_scan(&text).is_some(),
        "a whole scan state"
    );
    fs::write(&path, text).expect("write scan");
    let mut worker = bridge.open(BASE_TIME + 150);
    bridge.gateway.push_list(cut());
    bridge.scan(&mut worker, BASE_TIME + 185, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(2, "candidates 0"));
}

/// A post dispatched after a window's last page was checkpointed, but before
/// that window completed, waits for the next window: the one that completes
/// was listed wholly before the dispatch.
#[test]
fn a_window_checkpointed_before_the_dispatch_earns_it_nothing() {
    let bridge = Bridge::new("driver-checkpointed", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME - 200);
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(&mut worker, BASE_TIME - 100, reply_list(vec![]));
    drop(worker);
    let path = bridge.scratch.state.join("scan");
    let text = fs::read_to_string(&path).expect("scan file");
    let scan = crate::teams::parse_scan(&text).expect("scan parses");
    assert!(scan.pages > 0 && scan.cursor.is_none(), "{text}");
    assert!(scan.inflight.is_empty() && scan.listed.is_empty(), "{text}");
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(1, "candidates 0"));
}

/// An account check without an answer dispatches nothing and opens an outage
/// that holds the row: the row is posted once a later check closed it.
#[test]
fn a_lost_account_check_only_delays_the_dispatch() {
    let bridge = Bridge::after_profiles(
        "driver-lost-check",
        vec![ScriptedReply::DropAfterRead],
        ScriptedReply::DropAfterRead,
    );
    let (worker, nonce) = bridge.dispatch();
    assert_eq!(worker.status().unresolved, [nonce]);
}

/// A store that a rebaseline left and took back (the A-B-A path of the
/// self-hold specification) starts its scan numbers again: the clean count
/// of its unresolved post is void, durably, before the store is bound, and a
/// returning window that lists two copies leaves no count standing.
#[test]
fn a_store_taken_back_after_a_rebaseline_voids_its_clean_count() {
    let bridge = Bridge::new("driver-aba", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(2, "candidates 0"));
    let state = &bridge.scratch.state;
    let rebaseline = || {
        for name in ["binding", "scan", "seen", "halt", "current_target"] {
            let _ = fs::remove_file(state.join(name));
        }
        let _ = fs::remove_dir_all(state.join("ingress"));
    };
    rebaseline();
    bridge.scratch.write_target(FAKE_TEAM, OTHER_CHANNEL);
    let other = bridge.scratch.settings_all(&bridge.gateway.endpoint);
    let target_b = Worker::open(Scratch::client(&other), state, BASE_TIME + 150).expect("open B");
    assert!(
        target_b.status().unresolved.is_empty(),
        "B has its own store"
    );
    drop(target_b);
    rebaseline();
    bridge.scratch.write_target(FAKE_TEAM, FAKE_CHANNEL);
    drop(bridge.open(BASE_TIME + 200));
    assert_eq!(bridge.row(&nonce), clean_row(0, "no complete scan yet"));
    let mut worker = bridge.open(BASE_TIME + 210);
    let copies = vec![copy_of(&nonce, "copy-1"), copy_of(&nonce, "copy-2")];
    bridge.scan(&mut worker, BASE_TIME + 265, reply_list(copies));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(0, "candidates many"));
    bridge
        .resolve(&nonce, &["--not-sent"])
        .refused_with("0 of 2 clean scans");
    assert!(bridge.audit().is_empty());
}

/// A bound store whose scan file is gone numbers its scans from 0 again: the
/// clean count of its unresolved post is void.
#[test]
fn a_bound_store_without_its_scan_file_voids_its_clean_count() {
    let bridge = Bridge::new("driver-scanless", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(2, "candidates 0"));
    fs::remove_file(bridge.scratch.state.join("scan")).expect("drop the scan file");
    let intent = bridge.store_file("intents").join(&nonce);
    let before = fs::read_to_string(&intent).expect("intent");
    // Status writes nothing and already shows the void count.
    assert_eq!(bridge.row(&nonce), clean_row(0, "no complete scan yet"));
    assert_eq!(fs::read_to_string(&intent).expect("intent"), before);
    drop(bridge.open(BASE_TIME + 150));
    assert_ne!(
        fs::read_to_string(&intent).expect("intent"),
        before,
        "reset durably"
    );
    assert_eq!(bridge.row(&nonce), clean_row(0, "no complete scan yet"));
}

/// Past the last window an intent can name, a complete window clears a
/// clean count instead of keeping it: the count fails closed.
#[test]
fn the_last_window_clears_a_clean_count() {
    let bridge = Bridge::new("driver-last-window", ScriptedReply::DropAfterRead);
    let (mut worker, nonce) = bridge.dispatch();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    assert_eq!(bridge.row(&nonce), clean_row(1, "candidates 0"));
    drop(worker);
    let path = bridge.scratch.state.join("scan");
    let text = fs::read_to_string(&path).expect("scan file");
    let mut scan = crate::teams::parse_scan(&text).expect("scan parses");
    scan.scan = i64::MAX.unsigned_abs();
    fs::write(&path, crate::teams::render_scan(&scan)).expect("write scan");
    let mut worker = bridge.open(BASE_TIME + 100);
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    drop(worker);
    assert_eq!(bridge.row(&nonce), clean_row(0, "no complete scan yet"));
}

#[test]
fn status_is_unreadable_where_an_open_refuses_the_intents() {
    // A sent post whose created id is gone.
    let bridge = Bridge::new("driver-coherent-sent", reply_send("created-one"));
    let (worker, _) = bridge.dispatch();
    drop(worker);
    assert!(bridge.status().contains("unresolved: none"));
    let sent = bridge.store_file("sent-ids");
    let rows = parse_sent_ids(&fs::read_to_string(&sent).expect("sent ids")).expect("rows");
    assert_eq!(rows.len(), 1);
    fs::write(&sent, render_sent_ids(&[])).expect("drop the proof");
    assert!(bridge.status().contains("unresolved: unreadable"));
    assert!(
        Worker::open(
            Scratch::client(&bridge.settings),
            &bridge.scratch.state,
            BASE_TIME
        )
        .is_err()
    );

    // A dispatched post whose seq the manifest closed.
    let bridge = Bridge::new("driver-coherent-open", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    assert!(bridge.row(&nonce).starts_with("clean scans 0/2"));
    let path = bridge.store_file("nonce");
    let mut manifest = parse_nonce(&fs::read_to_string(&path).expect("nonce")).expect("manifest");
    assert_eq!(manifest.open.len(), 1);
    manifest.open.clear();
    fs::write(&path, render_nonce(&manifest)).expect("close the seq");
    assert!(bridge.status().contains("unresolved: unreadable"));
    assert!(
        Worker::open(
            Scratch::client(&bridge.settings),
            &bridge.scratch.state,
            BASE_TIME
        )
        .is_err()
    );
}

#[test]
fn a_sent_id_whose_settlement_waits_is_reported_pending_and_settles_later() {
    let bridge = Bridge::new("driver-pending", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    let cursor = bridge.dir().join(CURSOR_FILE);
    let cursor_text = fs::read(&cursor).expect("outbound cursor");
    fs::remove_file(&cursor).expect("make settlement wait");
    let output = bridge.resolve(&nonce, &["--sent", "owner-created"]);
    assert_eq!(output.code, 0, "{}\n{}", output.out, output.err);
    assert!(
        output
            .out
            .contains(&format!("resolved {nonce} as sent \"owner-created\"")),
        "{}",
        output.out
    );
    assert!(output.out.contains(&format!("settlement pending: {nonce}")));
    assert!(output.out.contains("inbound stays held (1 unresolved)"));
    assert!(!output.out.contains("later posts follow"));
    assert_eq!(bridge.audit().len(), 1);
    assert_eq!(
        bridge.row(&nonce),
        clean_row(0, "proved: created id durable, settlement pending")
    );
    for words in [&["--sent", "another-id"][..], &["--not-sent"][..]] {
        bridge.resolve(&nonce, words).refused_with("is durable");
    }
    assert_eq!(bridge.audit().len(), 1, "an accepted proof is audited once");
    fs::write(&cursor, cursor_text).expect("restore the cursor");
    drop(bridge.open(BASE_TIME + 301));
    assert!(bridge.status().contains("unresolved: none"));
}

#[test]
fn an_absent_or_irregular_owner_lock_refuses_with_its_reason() {
    let bridge = Bridge::new("driver-lock-text", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    let owner = bridge.scratch.state.join("owner.lock");
    fs::remove_file(&owner).expect("remove lock");
    bridge
        .resolve(&nonce, &["--sent", "claimed-id"])
        .refused_with("ae teams: no bridge state (no owner lock); nothing was resolved");
    fs::create_dir(&owner).expect("irregular lock node");
    bridge
        .resolve(&nonce, &["--sent", "claimed-id"])
        .refused_with(
            "ae teams: state unknown (the owner lock could not be probed); nothing was resolved",
        );
    assert!(bridge.audit().is_empty());
}

#[test]
fn a_session_meta_the_inventory_refuses_proves_no_owner_name() {
    let bridge = Bridge::new("driver-meta-link", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    assert!(bridge.row(&nonce).starts_with("clean scans 0/2"));
    // The same meta bytes, reached through a link the inventory refuses.
    let meta = bridge.dir().join("meta");
    let elsewhere = bridge.scratch.root.join("meta-elsewhere");
    fs::rename(&meta, &elsewhere).expect("move meta");
    std::os::unix::fs::symlink(&elsewhere, &meta).expect("link meta");
    let status = bridge.status();
    assert!(
        status.contains(&format!("{nonce}  age 4m  owner row, session ?")),
        "{status}"
    );
    assert!(!status.contains("session alpha"));
}

#[test]
fn the_cli_entry_reads_the_caller_for_resolve_only() {
    let bridge = Bridge::new("driver-run-by", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    let asked = std::cell::Cell::new(0_u8);
    let unknown = || -> Result<String, &'static str> {
        asked.set(asked.get() + 1);
        Err("caller unknown")
    };
    let named = || -> Result<String, &'static str> { Ok("aedev/lead".to_owned()) };
    let run = |args: &[&str], caller: &dyn Fn() -> Result<String, &'static str>| {
        let tail = bridge.tail(args);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code =
            crate::teams_lifecycle::run_by(&bridge.scratch.root, &tail, caller, &mut out, &mut err)
                .expect("lifecycle output");
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).expect("utf-8");
        (code, text(out), text(err))
    };
    let (code, out, _) = run(&["status"], &unknown);
    assert_eq!(code, 0);
    assert!(out.contains(&nonce), "{out}");
    assert_eq!(asked.get(), 0, "status reads no caller");
    let (code, _, err) = run(&["resolve", &nonce, "--sent", "by-id"], &unknown);
    assert_eq!(code, crate::state::EXIT_FAILED);
    assert!(err.contains("caller unknown"), "{err}");
    assert_eq!(asked.get(), 1);
    assert!(bridge.audit().is_empty());
    let (code, out, err) = run(&["resolve", &nonce, "--sent", "by-id"], &named);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(&format!("resolved {nonce} as sent \"by-id\"")),
        "{out}"
    );
    let lines = bridge.audit();
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains("\"actor\":\"aedev/lead\""),
        "{}",
        lines[0]
    );
}

#[test]
fn the_audited_actor_is_human_or_a_fully_named_seat() {
    use crate::teams_lifecycle::actor;
    assert_eq!(actor(None, None, None).as_deref(), Ok("human"));
    assert_eq!(
        actor(Some(""), Some("s"), Some("a")).as_deref(),
        Ok("human")
    );
    assert_eq!(
        actor(Some("spawned.1"), Some("aedev"), Some("lead")).as_deref(),
        Ok("aedev/lead")
    );
    for (session, agent) in [
        (Some("aedev"), Some("")),
        (None, Some("lead")),
        (Some("aedev"), None),
        (Some(""), Some("lead")),
    ] {
        assert!(actor(Some("spawned.1"), session, agent).is_err());
    }
}

/// Record `config` and the scratch home as the bridge source, as a start does.
fn record_source(bridge: &Bridge, config: PathBuf) {
    crate::teams_lifecycle::source::write(
        &bridge.scratch.state,
        &crate::teams_lifecycle::source::Source {
            config,
            home: bridge.scratch.home.clone(),
        },
    )
    .expect("record the bridge source");
}

/// The words of a refusal on a source that names no bridge here.
const DIFFERS: &str = "a different --config or --home names no bridge here; nothing was resolved";

#[test]
fn a_resolve_acts_on_the_recorded_source_over_an_unrelated_preamble() {
    let bridge = Bridge::new("driver-source-preamble", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    record_source(&bridge, bridge.scratch.config_path());
    // A preamble config that does not exist: only the record can name the
    // settings this resolution loads.
    let unrelated = bridge.scratch.root.join("unrelated-config");
    let tail = vec![
        "--preamble-config".to_owned(),
        unrelated.display().to_string(),
        "resolve".to_owned(),
        nonce.clone(),
        "--sent".to_owned(),
        "by-source".to_owned(),
    ];
    let output = run_at(&bridge.scratch.root, &tail);
    assert_eq!(output.code, 0, "{}\n{}", output.out, output.err);
    assert!(
        output.out.contains(&format!("resolved {nonce} as sent")),
        "{}",
        output.out
    );
    assert_eq!(bridge.audit().len(), 1);
}

#[test]
fn a_damaged_or_differing_source_refuses_resolve_and_leaves_the_intent() {
    let bridge = Bridge::new("driver-source-refusals", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    let intent = bridge.store_file("intents").join(&nonce);
    let before = fs::read(&intent).expect("intent bytes");
    fs::write(bridge.scratch.state.join("source"), b"bad source\n").expect("damage the source");
    bridge
        .resolve(&nonce, &["--sent", "by-damaged"])
        .refused_with("the bridge source is unreadable");
    // The same settings under another path: only the record differs.
    let elsewhere = bridge.scratch.root.join("config-elsewhere");
    fs::copy(bridge.scratch.config_path(), &elsewhere).expect("copy the config");
    record_source(&bridge, elsewhere);
    bridge
        .resolve(&nonce, &["--sent", "by-differs"])
        .refused_with(DIFFERS);
    assert_eq!(fs::read(&intent).expect("intent bytes"), before);
    assert!(bridge.audit().is_empty());
}

/// A source move that wins the control lock while a resolve waits for it is
/// what that resolve weighs: a typed path that matched the old record names
/// no bridge any more, and nothing is resolved.
#[test]
fn a_source_moved_while_resolve_waits_for_the_control_lock_refuses() {
    let bridge = Bridge::new("driver-source-move", ScriptedReply::DropAfterRead);
    let (worker, nonce) = bridge.dispatch();
    drop(worker);
    record_source(&bridge, bridge.scratch.config_path());
    let moved = bridge.scratch.root.join("config-moved");
    fs::copy(bridge.scratch.config_path(), &moved).expect("copy the config");
    let intent = bridge.store_file("intents").join(&nonce);
    let before = fs::read(&intent).expect("intent bytes");
    let control = store::lock(&bridge.scratch.state.join("control.lock"), Duration::ZERO)
        .expect("hold the control lock");
    let root = bridge.scratch.root.clone();
    let tail = bridge.tail(&["resolve", &nonce, "--sent", "by-stale-source"]);
    let output = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| run_at(&root, &tail));
        // The waiter reads the old record, then blocks on the control lock.
        // Whichever it reads, the refusal is the same.
        std::thread::sleep(Duration::from_millis(300));
        record_source(&bridge, moved);
        drop(control);
        waiter.join().expect("the resolve thread")
    });
    output.refused_with(DIFFERS);
    assert_eq!(fs::read(&intent).expect("intent bytes"), before);
    assert!(bridge.audit().is_empty());
}
