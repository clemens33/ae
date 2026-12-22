//! Operator resolution of an ambiguous Teams post, through the lifecycle
//! entry point and the real worker and outbound pumps. All inputs are synthetic.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::json::Value;
use crate::store;
use crate::teams::{CURSOR_FILE, Pumps, Settings, Worker};
use crate::telegram::routing::Seat;

use super::Crash;
use super::fixture::{
    ALPHA_SID, BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FakeGateway, FakeWorld,
    RealSensorEffects, Scratch, ScriptedReply, append_chat, drain_passes, extract_nonce,
    make_session, reply_list, reply_profile, reply_send, root_item,
};

const FIRST: &str = "outbound-content-private";
const LATER: &str = "waiting-row-content-private";
const HELD: &str = "held-root-content-private";

struct Bridge {
    scratch: Scratch,
    gateway: FakeGateway,
    settings: Settings,
    world: FakeWorld,
    effects: RealSensorEffects,
}

impl Bridge {
    fn new(tag: &str, send: ScriptedReply) -> Self {
        let scratch = Scratch::new(tag);
        // Every newly opened client proves its account before its first call.
        let profiles = (0..12).map(|_| reply_profile(FAKE_ACCOUNT)).collect();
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

    fn pumps(&self, started: i64) -> Pumps {
        Pumps::new(&self.scratch.state, &self.settings, started - 600).expect("open pumps")
    }

    fn dispatch(&self, worker: &mut Worker, pumps: &mut Pumps) -> String {
        append_chat(self.dir(), BASE_TIME + 1, "lead", FIRST);
        let _ = pumps.pass(
            worker,
            BASE_TIME + 5,
            &self.world,
            &self.scratch.config_path(),
        );
        let bodies = self.gateway.sent_bodies();
        assert_eq!(bodies.len(), 1);
        extract_nonce(&bodies[0]).expect("post nonce")
    }

    fn scan(&self, worker: &mut Worker, now: i64, reply: ScriptedReply) {
        self.gateway.push_list(reply);
        let _ = worker.cycle(now, &self.world, &self.effects);
    }

    fn intent(&self, nonce: &str) -> PathBuf {
        self.scratch
            .target_dir(&self.settings)
            .join("intents")
            .join(nonce)
    }

    fn stop(&self) {
        self.command(&["stop"]).success();
    }

    fn command(&self, args: &[&str]) -> Output {
        let mut tail = vec![
            "--config".to_owned(),
            self.scratch.config_path().display().to_string(),
            "--home".to_owned(),
            self.scratch.home.display().to_string(),
        ];
        tail.extend(args.iter().map(|arg| (*arg).to_owned()));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::teams_lifecycle::run_with_actor(
            &self.scratch.root,
            &tail,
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

    fn resolve(&self, nonce: &str, words: &[&str]) -> Output {
        let mut args = vec!["resolve", nonce];
        args.extend_from_slice(words);
        self.command(&args)
    }

    fn status(&self) -> String {
        let output = self.command(&["status"]);
        output.success();
        output.out
    }
}

struct Output {
    code: u8,
    out: String,
    err: String,
}

impl Output {
    fn success(&self) {
        assert_eq!(self.code, 0, "{}\n{}", self.out, self.err);
    }

    fn refused(&self) {
        assert_ne!(self.code, 0, "{}\n{}", self.out, self.err);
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

fn held_root() -> Value {
    root_item(
        "held-root",
        BASE_TIME + 2,
        FAKE_ACCOUNT,
        &format!("@alpha {HELD}"),
    )
}

fn candidate(nonce: &str, id: &str) -> Value {
    root_item(
        id,
        BASE_TIME + 8,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] {FIRST}"),
    )
}

fn assert_view(bridge: &Bridge, nonce: &str, clean: u8, verdict: &str) {
    let status = bridge.status();
    let expected = format!(
        "    {nonce}  age 4m  owner row, session alpha  clean scans {clean}/2  scan: {verdict}"
    );
    assert!(status.lines().any(|line| line == expected), "{status}");
    assert!(status.contains("ae teams status -> ae teams stop -> ae teams resolve"));
    for private in [FIRST, LATER, HELD] {
        assert!(!status.contains(private), "status leaked body");
    }
}

fn audit(bridge: &Bridge) -> Vec<String> {
    fs::read_to_string(bridge.scratch.state.join("alerts"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(" teams resolve "))
        .map(ToOwned::to_owned)
        .collect()
}

fn free_owner(bridge: &Bridge) {
    free_control(bridge);
    drop(
        store::lock(&bridge.scratch.state.join("owner.lock"), Duration::ZERO).expect("owner lock"),
    );
}

fn free_control(bridge: &Bridge) {
    drop(
        store::lock(&bridge.scratch.state.join("control.lock"), Duration::ZERO)
            .expect("control lock"),
    );
}

#[test]
fn not_sent_requires_two_complete_scans_and_resumes_both_directions() {
    let bridge = Bridge::new("resolve-clean-two", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    append_chat(bridge.dir(), BASE_TIME + 7, "lead", LATER);
    let held = held_root();
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![held.clone()]));
    assert_eq!(worker.status().held, 1);
    assert!(bridge.effects.ask_ids().is_empty());
    assert_view(&bridge, &nonce, 1, "candidates 0");
    let waiting = pumps.pass(
        &mut worker,
        BASE_TIME + 66,
        &bridge.world,
        &bridge.scratch.config_path(),
    );
    assert_eq!(waiting.delivered, 0);
    assert_eq!(bridge.gateway.sent_bodies().len(), 1);
    drop(worker);
    drop(pumps);
    bridge.stop();
    let before = fs::read(bridge.intent(&nonce)).expect("intent");
    let refused = bridge.resolve(&nonce, &["--not-sent"]);
    refused.refused();
    assert!(
        refused.err.contains("1 of 2 clean scans"),
        "{}",
        refused.err
    );
    assert_eq!(fs::read(bridge.intent(&nonce)).expect("intent"), before);
    assert!(audit(&bridge).is_empty());

    let mut revived = bridge.open(BASE_TIME + 70);
    bridge.scan(
        &mut revived,
        BASE_TIME + 125,
        reply_list(vec![held.clone()]),
    );
    drop(revived);
    assert_view(&bridge, &nonce, 2, "candidates 0");
    let requests = bridge.gateway.tool_names();
    let output = bridge.resolve(&nonce, &["--not-sent"]);
    output.success();
    assert!(
        output
            .out
            .contains(&format!("resolved {nonce} as not sent"))
    );
    assert!(
        output
            .out
            .contains("next start: inbound routes (1 held roots)")
    );
    assert!(output.out.contains("start minus 600 s"));
    assert_eq!(bridge.gateway.tool_names(), requests, "resolve is local");
    let lines = audit(&bridge);
    assert_eq!(lines.len(), 1);
    assert_audit(&lines[0], &nonce, "not-sent", None);
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    assert_eq!(audit(&bridge), lines, "repeat writes no second audit");

    // A normal start opens a new worker and pumps with the new cutoff.
    let started = BASE_TIME + 130;
    let mut worker = bridge.open(started);
    let mut pumps = bridge.pumps(started);
    bridge.scan(&mut worker, started, reply_list(vec![held]));
    assert_eq!(bridge.effects.ask_ids().len(), 1);
    bridge.gateway.push_send(reply_send("retry-created"));
    bridge.gateway.push_send(reply_send("later-created"));
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        started + 1,
        &bridge.world,
        &bridge.scratch.config_path(),
        6,
    );
    assert_eq!(drained.delivered, 2);
    let bodies = bridge.gateway.sent_bodies();
    assert_eq!(bodies.len(), 3);
    assert!(bodies[1].contains(FIRST));
    assert!(bodies[2].contains(LATER));
    assert_ne!(extract_nonce(&bodies[1]).as_deref(), Some(nonce.as_str()));
    assert!(worker.status().unresolved.is_empty());
}

#[test]
fn sent_needs_no_clean_scan_and_held_roots_survive_the_new_age_floor() {
    let bridge = Bridge::new("resolve-sent-aged", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    let held = held_root();
    // This is a partial window. It holds an owner root, but earns no clean credit.
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(
        &mut worker,
        BASE_TIME + 65,
        continuation(vec![held.clone()]),
    );
    assert_eq!(worker.status().held, 1);
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    assert!(bridge.effects.ask_ids().is_empty());
    drop(worker);
    drop(pumps);
    bridge.stop();
    let requests = bridge.gateway.tool_names();
    let sent = bridge.resolve(&nonce, &["--sent", "existing-created"]);
    sent.success();
    assert!(
        sent.out
            .contains(&format!("resolved {nonce} as sent \"existing-created\""))
    );
    assert_eq!(bridge.gateway.tool_names(), requests);
    let lines = audit(&bridge);
    assert_eq!(lines.len(), 1);
    assert_audit(&lines[0], &nonce, "sent", Some("existing-created"));

    // The restart's age floor is newer than both the held root and the old row.
    let started = BASE_TIME + 90_000;
    append_chat(bridge.dir(), BASE_TIME + 10, "lead", "old unmirrored row");
    append_chat(bridge.dir(), started - 1, "lead", LATER);
    let mut worker = bridge.open(started);
    let mut pumps = bridge.pumps(started);
    // Complete the interrupted window, then begin a new one with a different
    // page order. The old held id is only on page two of the new window.
    bridge.scan(&mut worker, started, reply_list(vec![]));
    let previously_unheld = root_item(
        "old-unheld",
        BASE_TIME + 3,
        FAKE_ACCOUNT,
        "@alpha stale ask",
    );
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(
        &mut worker,
        started + 60,
        continuation(vec![previously_unheld]),
    );
    drop(worker);
    let mut worker = bridge.open(started + 61);
    bridge.scan(&mut worker, started + 62, reply_list(vec![held.clone()]));
    assert_eq!(
        bridge.effects.ask_ids().len(),
        1,
        "only the held root routes"
    );
    bridge.scan(&mut worker, started + 125, reply_list(vec![held]));
    assert_eq!(bridge.effects.ask_ids().len(), 1, "held root routes once");
    bridge.gateway.push_send(reply_send("later-created"));
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        started + 126,
        &bridge.world,
        &bridge.scratch.config_path(),
        6,
    );
    assert_eq!(drained.delivered, 1);
    let bodies = bridge.gateway.sent_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].contains(LATER));
}

fn assert_audit(line: &str, nonce: &str, resolution: &str, id: Option<&str>) {
    let (ts, body) = line
        .split_once(" teams resolve ")
        .expect("audit line shape");
    assert_eq!(
        ts,
        crate::time::Timestamp::from_epoch(BASE_TIME + 300).to_string()
    );
    let object = crate::json::parse(body).expect("audit object");
    assert_eq!(object.get_str("nonce"), Some(nonce));
    assert_eq!(object.get_str("resolution"), Some(resolution));
    assert_eq!(object.get_str("id"), id);
    assert_eq!(object.get_str("actor"), Some("orch/lead"));
    assert!(!line.contains(FIRST));
}

#[test]
fn a_partial_window_with_positive_evidence_refuses_not_sent_and_a_complete_one_resets() {
    let bridge = Bridge::new("resolve-candidate-reset", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    assert_view(&bridge, &nonce, 2, "candidates 0");
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(
        &mut worker,
        BASE_TIME + 185,
        continuation(vec![candidate(&nonce, "copy-a")]),
    );
    drop(worker);
    assert_view(&bridge, &nonce, 2, "candidates 1 (open scan)");
    let before = fs::read(bridge.intent(&nonce)).expect("intent");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    assert_eq!(fs::read(bridge.intent(&nonce)).expect("intent"), before);
    assert!(audit(&bridge).is_empty());
    let mut worker = bridge.open(BASE_TIME + 186);
    bridge.scan(
        &mut worker,
        BASE_TIME + 187,
        reply_list(vec![candidate(&nonce, "copy-b")]),
    );
    assert_view(&bridge, &nonce, 0, "candidates many");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    bridge.scan(&mut worker, BASE_TIME + 248, reply_list(vec![]));
    assert_view(&bridge, &nonce, 1, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    bridge.scan(&mut worker, BASE_TIME + 309, reply_list(vec![]));
    assert_view(&bridge, &nonce, 2, "candidates 0");
    drop(worker);
    bridge.resolve(&nonce, &["--not-sent"]).success();
}

#[test]
fn a_window_started_before_dispatch_earns_no_credit_but_a_fresh_restart_does() {
    let bridge = Bridge::new("resolve-whole-window", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(&mut worker, BASE_TIME + 1, continuation(vec![]));
    drop(worker);
    let mut worker = bridge.open(BASE_TIME + 2);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    bridge.resolve(&nonce, &["--not-sent"]).refused();

    // A cut page on its own earns nothing. A full new traversal at a
    // reduced top completes and earns exactly one credit.
    let cut = ScriptedReply::SseResult {
        text: "{\"items\":[{\"id\":\"cut".to_owned(),
    };
    bridge.gateway.push_list(cut);
    bridge.scan(&mut worker, BASE_TIME + 125, ScriptedReply::DropAfterRead);
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    bridge.scan(&mut worker, BASE_TIME + 185, reply_list(vec![]));
    assert_view(&bridge, &nonce, 1, "candidates 0");
    // A malformed item cannot prove the absence of a copy.
    bridge.scan(
        &mut worker,
        BASE_TIME + 245,
        reply_list(vec![Value::obj([(
            "body",
            Value::str(format!("[ae {nonce}]")),
        )])]),
    );
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    bridge.scan(&mut worker, BASE_TIME + 305, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 1, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    let mut worker = bridge.open(BASE_TIME + 306);
    bridge.scan(&mut worker, BASE_TIME + 365, reply_list(vec![]));
    assert_view(&bridge, &nonce, 2, "candidates 0");
    drop(worker);
    bridge.resolve(&nonce, &["--not-sent"]).success();
}

#[test]
fn a_replayed_final_page_cannot_count_as_two_clean_scans() {
    let bridge = Bridge::new("resolve-replay-clean", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    let scan_file = bridge.scratch.state.join("scan");
    let final_page = fs::read(&scan_file).expect("checkpoint");
    let mut worker = bridge.open(BASE_TIME + 66);
    bridge.scan(&mut worker, BASE_TIME + 67, ScriptedReply::DropAfterRead);
    drop(worker);
    assert_view(&bridge, &nonce, 1, "candidates 0");
    // Model death after the per-intent credit reached disk but before the
    // final page checkpoint advanced. No second complete traversal occurred.
    fs::write(&scan_file, final_page).expect("restore old checkpoint");
    let mut worker = bridge.open(BASE_TIME + 68);
    bridge.scan(&mut worker, BASE_TIME + 69, ScriptedReply::DropAfterRead);
    drop(worker);
    assert_view(&bridge, &nonce, 1, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    let mut worker = bridge.open(BASE_TIME + 70);
    bridge.scan(&mut worker, BASE_TIME + 130, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 2, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).success();
}

#[test]
fn a_legacy_intent_needs_two_fresh_complete_windows() {
    let bridge = Bridge::new("resolve-legacy", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(&mut worker, BASE_TIME + 125, continuation(vec![]));
    drop(worker);
    // Install the exact older intent schema, keeping the real owner/nonce.
    let path = bridge.intent(&nonce);
    let text = fs::read_to_string(&path).expect("intent");
    let mut value = crate::json::parse(text.trim_end()).expect("intent object");
    let Value::Obj(fields) = &mut value else {
        panic!("intent object")
    };
    fields.retain(|(key, _)| key != "clean" && key != "next");
    fs::write(&path, format!("{}\n", value.render())).expect("legacy intent");
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    let mut worker = bridge.open(BASE_TIME + 126);
    bridge.scan(&mut worker, BASE_TIME + 127, reply_list(vec![]));
    assert_view(&bridge, &nonce, 0, "no complete scan yet");
    bridge.scan(&mut worker, BASE_TIME + 188, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 1, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    let mut worker = bridge.open(BASE_TIME + 189);
    bridge.scan(&mut worker, BASE_TIME + 249, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 2, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).success();
}

#[test]
fn a_durable_created_id_is_proof_even_when_outbound_settlement_must_retry() {
    let bridge = Bridge::new("resolve-proved-retry", reply_send("durable-created"));
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    worker.crash_at(Crash::SentId);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    drop(worker);
    drop(pumps);
    let cursor = bridge.dir().join(CURSOR_FILE);
    let cursor_text = fs::read(&cursor).expect("durable starting cursor");
    fs::remove_file(&cursor).expect("make settlement retry");
    assert_view(
        &bridge,
        &nonce,
        0,
        "proved: created id durable, settlement pending",
    );
    let before = fs::read(bridge.intent(&nonce)).expect("dispatched intent");
    let requests = bridge.gateway.tool_names();
    for resolution in [&["--not-sent"][..], &["--sent", "contradictory-id"][..]] {
        let output = bridge.resolve(&nonce, resolution);
        output.refused();
        assert!(
            !output.err.contains("clean scans"),
            "proof must precede count"
        );
        assert_eq!(fs::read(bridge.intent(&nonce)).expect("intent"), before);
        assert!(audit(&bridge).is_empty());
        let worker = bridge.open(BASE_TIME + 6);
        assert_eq!(worker.status().unresolved, vec![nonce.clone()]);
    }
    fs::write(&cursor, cursor_text).expect("restore starting cursor");
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    let mut worker = bridge.open(BASE_TIME + 7);
    assert!(
        worker.status().unresolved.is_empty(),
        "the durable proof settled"
    );
    assert_eq!(bridge.gateway.tool_names(), requests);
    assert!(audit(&bridge).is_empty());
    append_chat(bridge.dir(), BASE_TIME + 8, "lead", LATER);
    bridge.gateway.push_send(reply_send("later-created"));
    let mut pumps = bridge.pumps(BASE_TIME + 9);
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &bridge.world,
        &bridge.scratch.config_path(),
        4,
    );
    assert_eq!(drained.delivered, 1);
    let bodies = bridge.gateway.sent_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].contains(LATER));
}

#[test]
fn status_lists_every_owner_read_only_while_the_daemon_lock_is_held() {
    let mut bridge = Bridge::new("resolve-status-two", ScriptedReply::DropAfterRead);
    let beta = make_session(
        &bridge.scratch.root,
        "beta",
        super::fixture::BETA_SID,
        false,
    );
    bridge.world.sessions.push(beta.clone());
    let mut worker = bridge.open(BASE_TIME);
    free_control(&bridge);
    let held_lock = store::lock(&bridge.scratch.state.join("owner.lock"), Duration::ZERO)
        .expect("daemon owner lock");
    bridge.gateway.push_send(ScriptedReply::DropAfterRead);
    append_chat(bridge.dir(), BASE_TIME + 1, "lead", FIRST);
    append_chat(&beta.dir, BASE_TIME + 2, "lead", LATER);
    let mut pumps = bridge.pumps(BASE_TIME);
    let _ = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &bridge.world,
        &bridge.scratch.config_path(),
        4,
    );
    let bodies = bridge.gateway.sent_bodies();
    assert_eq!(bodies.len(), 2);
    let by_body = |text: &str| {
        extract_nonce(
            bodies
                .iter()
                .find(|body| body.contains(text))
                .expect("body"),
        )
        .expect("nonce")
    };
    let alpha_nonce = by_body(FIRST);
    let beta_nonce = by_body(LATER);
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![held_root()]));
    let before = Scratch::collect_text_tree(&bridge.scratch.state);
    let status = bridge.status();
    assert!(
        status.contains("unresolved: 2 (inbound held: 1 roots; later posts of each owner wait)")
    );
    assert!(status.contains(&format!(
        "{alpha_nonce}  age 4m  owner row, session alpha  clean scans 1/2  scan: candidates 0"
    )));
    assert!(status.contains(&format!(
        "{beta_nonce}  age 4m  owner row, session beta  clean scans 1/2  scan: candidates 0"
    )));
    for private in [FIRST, LATER, HELD] {
        assert!(!status.contains(private));
    }
    let calls = bridge.gateway.tool_names();
    let refusal = bridge.resolve(&alpha_nonce, &["--sent", "claimed-id"]);
    refusal.refused();
    assert!(refusal.err.contains("ae teams stop first"));
    assert_eq!(bridge.gateway.tool_names(), calls);
    assert_eq!(Scratch::collect_text_tree(&bridge.scratch.state), before);
    assert!(audit(&bridge).is_empty());
    drop(held_lock);
    drop(worker);
    // An intent of a former session incarnation cannot take the new name.
    super::fixture::write_session_meta(
        bridge.dir(),
        "replacement",
        super::fixture::REUSED_SID,
        false,
    );
    let status = bridge.status();
    assert!(status.contains(&format!("{alpha_nonce}  age 4m  owner row, session ?")));
    assert!(!status.contains("session replacement"));
}

#[test]
fn a_damaged_bound_store_is_neither_clear_nor_bootstrapped_by_resolution() {
    let bridge = Bridge::new("resolve-damaged", ScriptedReply::DropAfterRead);
    assert!(bridge.status().contains("unresolved: none"));
    bridge
        .resolve("unknown-nonce", &["--sent", "claimed"])
        .refused();
    assert!(!bridge.scratch.state.exists(), "no state is bootstrapped");
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    drop(worker);
    fs::remove_file(bridge.intent(&nonce)).expect("delete required intent");
    let before = Scratch::collect_text_tree(&bridge.scratch.state);
    assert!(bridge.status().contains("unresolved: unreadable"));
    bridge.resolve(&nonce, &["--sent", "claimed"]).refused();
    assert_eq!(Scratch::collect_text_tree(&bridge.scratch.state), before);
    let target = bridge.scratch.target_dir(&bridge.settings);
    fs::rename(&target, target.with_extension("parked")).expect("missing bound store");
    assert!(bridge.status().contains("unresolved: unreadable"));
    bridge.resolve(&nonce, &["--sent", "claimed"]).refused();
    assert!(!target.exists());
}

#[test]
fn invalid_resolutions_never_write_or_claim_a_known_id() {
    let bridge = Bridge::new("resolve-invalid", reply_send("known-created"));
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let closed = bridge.dispatch(&mut worker, &mut pumps);
    assert!(worker.status().unresolved.is_empty());
    bridge.gateway.push_send(ScriptedReply::DropAfterRead);
    append_chat(bridge.dir(), BASE_TIME + 10, "lead", LATER);
    let _ = pumps.pass(
        &mut worker,
        BASE_TIME + 15,
        &bridge.world,
        &bridge.scratch.config_path(),
    );
    let nonce = extract_nonce(&bridge.gateway.sent_bodies()[1]).expect("unresolved nonce");
    drop(worker);
    let before = Scratch::collect_text_tree(&bridge.scratch.state);
    for args in [
        vec!["resolve"],
        vec!["resolve", &nonce],
        vec!["resolve", &nonce, "--sent"],
        vec!["resolve", &nonce, "--not-sent", "--sent", "id"],
        vec!["resolve", &nonce, "--not-sent", "extra"],
    ] {
        let result = bridge.command(&args);
        assert_eq!(result.code, 2, "{}", result.err);
    }
    bridge.resolve(&closed, &["--sent", "other-id"]).refused();
    bridge
        .resolve("unknown-nonce", &["--sent", "other-id"])
        .refused();
    bridge
        .resolve(&nonce, &["--sent", "known-created"])
        .refused();
    bridge.resolve(&nonce, &["--sent", ""]).refused();
    bridge
        .resolve(&nonce, &["--sent", "control\ncharacter"])
        .refused();
    bridge
        .resolve(&nonce, &["--sent", &"é".repeat(129)])
        .refused();
    assert_eq!(Scratch::collect_text_tree(&bridge.scratch.state), before);
    assert!(audit(&bridge).is_empty());
    // Opaque ID with punctuation and multibyte content, exactly 256 bytes.
    let id = format!("{}\"/", "é".repeat(127));
    bridge.resolve(&nonce, &["--sent", &id]).success();
    let lines = audit(&bridge);
    assert_eq!(lines.len(), 1);
    assert_audit(&lines[0], &nonce, "sent", Some(&id));
    assert!(bridge.status().contains("unresolved: none"));
}

#[test]
fn an_audit_write_failure_reports_the_effect_and_cannot_repeat_the_resolution() {
    let bridge = Bridge::new("resolve-audit-fail", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    drop(worker);
    let path = bridge.scratch.state.join("alerts");
    if path.exists() {
        fs::remove_file(&path).expect("remove alerts");
    }
    fs::create_dir(&path).expect("make append fail");
    let output = bridge.resolve(&nonce, &["--sent", "created"]);
    output.refused();
    assert!(
        output
            .err
            .contains(&format!("resolved but not audited: {nonce}")),
        "{}",
        output.err
    );
    assert!(
        bridge.status().contains("unresolved: none"),
        "effect is durable despite audit failure"
    );
    fs::remove_dir(&path).expect("restore audit path");
    bridge.resolve(&nonce, &["--sent", "created"]).refused();
    assert!(audit(&bridge).is_empty());
}

#[test]
fn a_cursor_restart_discarding_the_pre_dispatch_prefix_can_count_the_replacement() {
    let bridge = Bridge::new("resolve-restart-prefix", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    worker.crash_at(Crash::PageCheckpointed);
    bridge.scan(&mut worker, BASE_TIME + 1, continuation(vec![]));
    drop(worker);
    let mut worker = bridge.open(BASE_TIME + 2);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    // Cut continuation, a brand-new page 1, then a completed traversal.
    bridge.gateway.push_list(ScriptedReply::SseResult {
        text: "{\"items\":[{\"id\":\"cut".to_owned(),
    });
    bridge.scan(&mut worker, BASE_TIME + 65, reply_list(vec![]));
    assert_view(&bridge, &nonce, 1, "candidates 0");
    drop(worker);
    bridge.resolve(&nonce, &["--not-sent"]).refused();
    let mut worker = bridge.open(BASE_TIME + 66);
    bridge.scan(&mut worker, BASE_TIME + 125, reply_list(vec![]));
    drop(worker);
    assert_view(&bridge, &nonce, 2, "candidates 0");
    bridge.resolve(&nonce, &["--not-sent"]).success();
}

#[test]
fn age_exemption_ends_when_a_complete_window_omits_a_held_root_or_disposes_it() {
    let bridge = Bridge::new("resolve-held-prune", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    let untouched = held_root();
    let foreign = root_item(
        "foreign-later",
        BASE_TIME + 3,
        FAKE_ACCOUNT,
        "@alpha eligible initially",
    );
    let self_echo = root_item(
        "echo-later",
        BASE_TIME + 4,
        FAKE_ACCOUNT,
        "@alpha eligible initially",
    );
    bridge.scan(
        &mut worker,
        BASE_TIME + 65,
        reply_list(vec![untouched.clone(), foreign, self_echo]),
    );
    assert_eq!(worker.status().held, 3);
    drop(worker);
    bridge
        .resolve(&nonce, &["--sent", "existing-created"])
        .success();
    let started = BASE_TIME + 90_000;
    let mut worker = bridge.open(started);
    // The old id alone cannot bypass sender or self filtering.
    let foreign = root_item(
        "foreign-later",
        BASE_TIME + 3,
        "foreign-user",
        "@alpha foreign now",
    );
    let self_echo = root_item("echo-later", BASE_TIME + 4, FAKE_ACCOUNT, "[ae self echo]");
    bridge.scan(&mut worker, started, reply_list(vec![foreign, self_echo]));
    assert_eq!(
        worker.status().held,
        0,
        "complete scan prunes absent and disposed roots"
    );
    assert!(bridge.effects.ask_ids().is_empty());
    drop(worker);
    let mut worker = bridge.open(started + 61);
    bridge.scan(&mut worker, started + 62, reply_list(vec![untouched]));
    assert!(
        bridge.effects.ask_ids().is_empty(),
        "an absent old root lost its exemption"
    );
}

#[test]
fn an_irregular_owner_lock_and_an_absent_owner_lock_refuse_a_valid_nonce() {
    let bridge = Bridge::new("resolve-bad-lock", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    free_owner(&bridge);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    drop(worker);
    let owner = bridge.scratch.state.join("owner.lock");
    fs::remove_file(&owner).expect("remove lock");
    let before = fs::read(bridge.intent(&nonce)).expect("intent");
    bridge.resolve(&nonce, &["--sent", "claimed-id"]).refused();
    assert!(!owner.exists());
    fs::create_dir(&owner).expect("irregular lock node");
    bridge.resolve(&nonce, &["--sent", "claimed-id"]).refused();
    assert!(owner.is_dir());
    assert_eq!(fs::read(bridge.intent(&nonce)).expect("intent"), before);
    assert!(audit(&bridge).is_empty());
}

#[test]
fn a_torn_or_out_of_range_clean_count_is_damaged() {
    let bridge = Bridge::new("resolve-damaged-count", ScriptedReply::DropAfterRead);
    let mut worker = bridge.open(BASE_TIME);
    let mut pumps = bridge.pumps(BASE_TIME);
    let nonce = bridge.dispatch(&mut worker, &mut pumps);
    let text = fs::read_to_string(bridge.intent(&nonce)).expect("intent");
    let value = crate::json::parse(text.trim_end()).expect("intent object");
    let Value::Obj(mut fields) = value else {
        panic!("intent object expected")
    };
    fields.retain(|(key, _)| key != "clean" && key != "next");
    let position = fields
        .iter()
        .position(|(key, _)| key == "at")
        .expect("at field")
        + 1;
    for suffix in [
        vec![("clean".to_owned(), Value::Num(1))],
        vec![("next".to_owned(), Value::Num(1))],
        vec![
            ("clean".to_owned(), Value::Num(3)),
            ("next".to_owned(), Value::Num(1)),
        ],
        vec![
            ("clean".to_owned(), Value::Num(-1)),
            ("next".to_owned(), Value::Num(1)),
        ],
        vec![
            ("clean".to_owned(), Value::Num(1)),
            ("next".to_owned(), Value::Num(-1)),
        ],
        vec![
            ("clean".to_owned(), Value::str("1")),
            ("next".to_owned(), Value::Num(1)),
        ],
    ] {
        let mut malformed = fields.clone();
        drop(malformed.splice(position..position, suffix));
        let text = format!("{}\n", Value::Obj(malformed).render());
        assert!(crate::teams::parse_intent(&text).is_none(), "{text}");
    }
    drop(fields.splice(
        position..position,
        [
            ("clean".to_owned(), Value::Num(2)),
            ("next".to_owned(), Value::Num(3)),
        ],
    ));
    let current = format!("{}\n", Value::Obj(fields).render());
    let parsed = crate::teams::parse_intent(&current).expect("valid count and next");
    assert_eq!(crate::teams::render_intent(&parsed), current);
}
